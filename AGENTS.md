# Agent instructions

Instructions for any AI agent (Codex, OpenCode, Gemini CLI, Cursor, Claude
Code…) working in this repository.

## Skills

Read the skill's `SKILL.md` before acting when its trigger matches.

| Skill | Trigger |
|---|---|
| [`report-lazarobox-issue`](skills/report-lazarobox-issue/SKILL.md) | lazarobox crashes, hangs, prints an error or behaves against its README while you work: offer to report it on GitHub, with the user's consent, after searching open and closed issues. |
| [`run-lazarobox`](skills/run-lazarobox/SKILL.md) | running, launching or driving lazarobox, or doing a manual or live check of a change on the real binary: use an isolated home and tmux session, never the user's config. |

## README languages

`README.md` is the full README in English (crates.io shows it) and
`README.es.md` is the same content in Spanish. Each file is in one language
only and starts with the language links. A change to one README changes the
other in the same pull request, with the same sections in the same order.
Code blocks, config keys, keys, commands and the texts lazarobox prints stay
as they are in both; English phrases the code matches (for example in
`src/core/ai/chat/next_step.rs`) are quoted as the code has them.

## Worktrees and build folders

Each git worktree builds into its own `target/`, which grows to 10-20 GB in
this repository (most of it `target/debug/incremental`). Nothing removes it
when the branch merges.

- When a branch's pull request merges, remove its worktree. Its commits are
  in `origin/main`, so nothing is lost; the build folder goes with it.
- Run `scripts/clean-builds.sh` after `git fetch` to see every worktree and
  build folder with its size, branch and merge state, and what removing each
  one affects. It only lists by default; `--apply` removes the oldest merged
  worktrees, with their local branches, until the total is under `--cap`
  (default 40G).
- It never removes the main checkout, the worktree it runs from, a locked
  worktree, the worktree of the base branch, a worktree with uncommitted
  changes or untracked files, one whose commits are not all in the base ref
  (`--base`, default `origin/main`), or one where a process is running a binary
  from inside it (for example `target/release/lazarobox`): it lists it as
  `running` and says which binary. Only a running executable counts, not a
  shell whose cwd is inside the worktree. The check reads `/proc` on Linux and
  `ps` on macOS; on other systems it prints a note that it was skipped, and on
  Linux a note when some processes (other users') could not be read. Ignored
  files, such as build output, go with a removed worktree.
- It never removes a build folder on its own, including a stray top-level
  `target-*`: those are listed only. Free one with `cargo clean`, after
  checking that no process runs a binary from it.
- Stale incremental cache: cargo creates a new `<crate>-<hash>` dir under
  `target/<profile>/incremental/` whenever build metadata changes and never
  removes the old ones; in the main checkout they reach tens of GB. The script
  lists, for every build folder it knows (main checkout, worktrees, stray
  `target-*`), the dirs there not modified for `--incremental-age DAYS`
  (default 3, at least 1: `0` is rejected), with count and size. It scans any
  `incremental` dir 2 or 3 levels down: `<build>/<profile>/incremental`, and
  cross-target or flycheck layouts such as
  `<build>/aarch64-apple-darwin/debug/incremental` and
  `<build>/flycheck0/debug/incremental`. A build folder, profile dir or
  `incremental` dir that is a symlink is skipped with a note, never followed,
  and an `incremental` dir whose real path is outside the build folder is
  skipped. `--apply` removes
  those dirs and nothing else in the build folder: it is compiler cache, so a
  stale dir costs at most a slower next build of that crate. This is
  independent of `--cap` and applies even under it. A build folder is skipped,
  with a message, when a process runs a binary from inside it or cargo/rustc is
  building there (a held `target/<profile>/.cargo-lock`, or a cargo/rustc
  process whose cwd or arguments are inside the worktree); where that cannot be
  detected it prints a note and skips. A race remains: cargo starting between
  that check and the delete can lose a dir it was about to use, which costs at
  worst a rebuild of that crate. The `--cap` decision uses the total after the
  pruning.
- Stale test/bin artifacts: cargo also never removes old
  `<name>-<16 hex>` executables in `target/<profile>/deps/` (one per build
  metadata hash; hundreds of copies of the test binary add up to GBs). For
  every build folder the script lists, in every `deps` dir found at the same
  depths as `incremental` (2 or 3 levels down, so cross-target and flycheck
  layouts too), the executable regular files named `<name>-<16 hex>` not
  modified for `--incremental-age DAYS`, with count and size, and always keeps
  the newest of each `<name>` however old. `--apply` removes them with their
  `.d`, `.dwp` and `.pdb` files. It never touches `.rlib`, `.rmeta`, `.so` or
  `.dylib` libraries, non-executable files, files without the 16-hex suffix, or
  a symlink; a symlinked build folder, profile dir or `deps` dir is skipped
  with a note, and so is a `deps` dir whose real path is outside the build
  folder. Same busy rules as the incremental cache (running binary or cargo
  building: skipped with a message), independent of `--cap` and counted before
  the cap decision. A stale artifact costs at most a rebuild of that test. Newest-per-name groups by name only, so the lib and bin unit-test executables of one package (both `<package>-<hash>`) compete: the older of the two may be pruned, at worst a relink of a test binary.
- No fixed build slots (`target-w1`, `target-w2`). What replaced them: each
  agent worktree builds into its own `target/`, runs `rm -rf target` after its
  checks, and the lighter dev profile (#677) keeps a cold build cheap.
- Rule for agents: when you build in a worktree, set `CARGO_INCREMENTAL=0`.
  Nothing enforces it (no config or script sets it). Worktree builds are cold
  and end with `rm -rf target`, so the incremental cache is never reused and
  only costs disk. The main checkout keeps incremental builds.
- Never run the full test suite from a worktree under `/tmp`: the app's jail
  refuses `/tmp` roots as too broad, and 168 lib tests fail there.
- A build folder holds compiler output only: removing it (`cargo clean`)
  costs a rebuild and nothing else. A worktree can hold uncommitted work:
  check it first, as the script does.
- Tests: `scripts/tests/clean-builds-test.sh`.
