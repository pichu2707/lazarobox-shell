# Design: Remote git (fetch, pull, push with the user's credentials)

Change `remote-git`, issue #973 (remainder). Input: `proposal.md`, explore (design B + A hardening), owner answers of 2026-12-10. Read at origin/main after v1.57.0 (#987).

Every git behaviour marked **[A#]** is assumed from knowledge, not run. Each one has a test in S1a/S1b that must pass before the gate (list in "Assumed git behaviours").

## Technical Approach

Unjailed git runs only against a **scratch bare repo** that lazarobox writes byte by byte, never in the user's repo. Its inputs are a validated URL and a branch or sha taken from the ask the user answered. Everything that touches the user's repo runs in the existing toolchain jail: the reads, the import of fetched objects, the ff-only merge. The scratch borrows the real object store read-only through `objects/info/alternates`, so a fetch downloads only new objects and a push reads the commit closure in place.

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
| D3 | Push from the scratch with alternates: `push <remote> <sha>:refs/heads/<b>` | `pack-objects` + `send-pack`; jailed push into the scratch first | Simplest option. One unjailed process. Only the closure of one sha is sent. A jailed copy would duplicate the history. |
| D4 | Fetch into the scratch, seeded with "have" refs (local `origin/<b>` and HEAD), then a **jailed** `fetch <scratch>` into the real repo | Unjailed fetch into the real repo (design A) | The user's repo never sees an unjailed git. This removes the TOCTOU and `.git` symlink residuals of design A. |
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

- **Where**: `Scratch::unique(scratch_parent(host), "gitnet")` gives `$XDG_RUNTIME_DIR/lazarobox-run/gitnet-<pid>-<n>-<nanos>` (0700; parent 0700). A worker's jail grants only its own run dir, so it never reaches a sibling.
- **Contents** (written by `scratch_files`): `HEAD` (`ref: refs/heads/lbx`), `config` (`[core] repositoryformatversion, bare = true`; `[extensions] objectformat` for sha256; `[remote "lbx"] url = "<url>"` plus an optional `pushurl`), `objects/info/alternates` (the canonical real `<common>/objects`), `refs/lbx/have-N`. Values are quoted; the validator refuses `"`, `\` and controls.
- **Refusals**: the real repo has its own `objects/info/alternates` (a chained alternate could reach another repo's objects); a symlinked `objects` dir; an objects dir outside the vouched common dir. Each gets its own notice.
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
| local: dirty tree / not ff / protected / detached / chained alternates / unsafe config origin | each has its own fixed refusal text |

## 8. Test seam and canary tests (no network)

- **Seam**: `NetCtx` takes `git`, `ssh` and `read`. The test `ssh` is a script that records its argv and env to a file, then runs `sh -c "$last_arg"` locally, so `git-upload-pack '/tmp/x/remote.git'` serves a temp bare "remote". Fetch and push then run end to end over ssh with no network. A second script prints `Host key verification failed.` and exits 255, for the notice tests. `HOME` is a temp dir with its own `.gitconfig`.
- **Canary**: the real repo gets a `.git/config` with `core.sshCommand`, `credential.helper=!canary`, `core.fsmonitor`, `core.askPass`, `url.<x>.insteadOf`, `include.path`, `core.alternateRefsCommand`, `uploadpack.packObjectsHook`, plus `pre-push`/`post-merge`/`reference-transaction` hooks. Each canary writes to an absolute path **outside every jail grant**: a marker there proves the canary ran unjailed. Run fetch, pull and push, then assert there is no marker. Jailed hook runs inside the root are allowed.
- **Per assumption**: one test each for [A1]–[A17], e.g. a global `core.sshCommand` loses to the env; a global `includeIf gitdir:<root>/` does not match the scratch **[A3]**; after a fetch the scratch alternates file is unchanged and the real objects dir gained nothing **[A4]**; a recording `alternateRefsCommand` proves the default would start a child **[A5]**.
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
- The outgoing list is counted against local remote-tracking refs, which a worker can change. The prompt says so.
- The user's global `pre-push` hooks and `core.hooksPath` never run; `includeIf gitdir:` never matches; `hasconfig:remote.*.url` matches only on the URL.
- Repos with `objects/info/alternates` (made by `clone --reference`) are refused.
- An unjailed git parses objects a worker can plant in the real object store. These are bugs in git's parser, outside lazarobox's control.
- Pull follows the same branch name on `origin`; `branch.<b>.merge` is ignored.
- A timeout during a push leaves the remote state unknown.

## Assumed git behaviours (each needs a test before the gate)

A1 empty `GIT_ASKPASS` disables `core.askPass` and `SSH_ASKPASS` · A2 `GIT_SSH_COMMAND` beats `core.sshCommand` · A3 `includeIf gitdir:` does not match the scratch · A4 fetch does not write the alternates file and stores objects only in the scratch · A5 the default alternate-refs path starts a child git in the alternate, and `alternateRefsCommand=true` stops it · A6 `protocol.file.allow=always` beats `protocol.allow=never` · A7 an unset `GIT_CONFIG_GLOBAL` reads both global files, and `--show-origin` lists included files · A8 `--end-of-options` works for fetch/push/merge/ls-remote on git 2.32 · A9 `get-url --push --all` applies `insteadOf`/`pushInsteadOf` · A10 a bare repo pushes a raw sha whose objects are only in the alternates · A11 BatchMode with StrictHostKeyChecking=yes fails fast on an unknown host · A12 a command-line `-c core.hooksPath` beats the global one · A13 after setsid, `/dev/tty` gives ENXIO · A14 global credential helpers apply in the scratch · A15 `transfer.fsckObjects` covers fetch · A16 RLIMIT_FSIZE ends git with a recognizable error · A17 the jailed import needs only read access to the scratch.

## Open Questions

- [ ] Should a `hasconfig:remote.*.url` include of the user apply? With D6 it does. Confirm this is wanted.
- [ ] Should chained-alternates repos be refused outright (v1 choice), or allowed when every alternate is outside worker-writable places?

## S1b notes (runner and scratch)

- `IdentitiesOnly=yes` is not forced any more. It stopped keys that only an agent holds (ssh-agent, hardware tokens without a `IdentityFile`), and the host and URL rules already bound what the key can reach.
- `KnownHostsCommand=none` needs OpenSSH 8.5 or later. The net step reads `ssh -V` (`ssh_known_hosts_command`); on an older or unreadable version only that option is left out and every other option stays. Nothing else fails open.
- `http.followRedirects=false` stays. A redirect gets its own notice (`NetFailure::Redirect`): set origin to the final URL, with `.git`.
- The scratch `config` is the only source of the URL: `get-url` must return exactly one value (`remote.<name>.url` is multi-valued, so a second value from any other config is refused).
- Runtime audit: `git/net.rs` may create dirs and files and remove its scratch dirs, and call `kill(pid, 0)`; `runner.rs` may `setsid` and `setrlimit(RLIMIT_FSIZE)`. Nothing else was widened.

## S1c notes (review gate fixes)

- ssh reads the config of the password-database home (`getpwuid`), not `$HOME`. The net step names one vetted file with `-F` (or `/dev/null`), forces `ProxyCommand=none` and `ProxyJump=none`, and runs `ssh -G` with the same `-o` options (without the proxy overrides, so a proxy in the config shows and is refused). The system config (`/etc/ssh/ssh_config` and its includes) is still read and is vetted like the user one.
- Every file that ssh or git read (configs, includes, known-hosts files, agent socket, `~/.gitconfig`, the XDG config, `/etc/gitconfig`) is judged by its nearest existing ancestor, canonicalized, whether or not it exists; a dangling link is refused. Env values that name a path get the same check.
- The scratch parent is not in `writable`: no worker rule reaches it, so no exemption is needed for the scratch config. It must be a real directory of the user with mode `& 077 == 0`; the scratch holds an `flock` while it lives.
- Residual risk, accepted: unjailed git parses packs a remote sends (and `pack.readReverseIndex=false`, `fetch.unpackLimit=1` and `transfer.unpackLimit=1` keep that surface small). A jailed pack step is a follow-up (tasks 7.5).
- Residual risk, accepted: an https URL whose public name resolves by DNS to a local address. Only local names are refused by suffix (`.local`, `.internal`, `.lan`, `.home`, `.corp`, `.intranet`, `.test`, ...).
- The unjailed tests that run the real ssh use a sandbox `-F` file plus `ProxyCommand=none` and `ProxyJump=none`; the system config is still read.
