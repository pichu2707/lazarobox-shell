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
