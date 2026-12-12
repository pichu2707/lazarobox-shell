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
