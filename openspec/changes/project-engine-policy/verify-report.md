# Verify report: Project engine policy, slice P2 (tasks 2.1-2.4)

Change: project-engine-policy (#658). PR #1042, branch feat/project-policy-p2. Mode: openspec, Strict TDD.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 2 WARNING, 2 SUGGESTION)

## Evidence
- `cargo test --locked`: lib 14818 passed, 0 failed, 3 ignored; all integration targets ok.
- `cargo fmt --check`: clean. `cargo clippy --locked --all-targets -- -D warnings`: clean.
- Tasks 2.1-2.4 checked in tasks.md; code state matches (ChatView::local, draw_local_badge, task_label_in, OFF_PROJECT, README, CHANGELOG).

## Strict TDD compliance
apply-progress.md has a RED/GREEN/Refactor table per task, not the "TDD Cycle Evidence" layout (no TRIANGULATE or SAFETY NET columns).
- RED files exist and pass now: src/ui/components/chat/local_tests.rs, src/core/menu/project_mark_tests.rs, src/app/app_tests/project_rule.rs (chat_local, open_menu tests).
- 2.4 is docs only (n/a).
- Triangulation present: local/no-rule/narrow/batch/all-badges cases; mark/no mark/global wins/draft swap/assignment unchanged.
- Safety net column absent: WARNING (format only).

## Spec compliance matrix
| Requirement / scenario | Test | Result |
|---|---|---|
| Local badge: next to ORCH | local_tests::the_local_badge_sits_left_of_the_orch_badge (+ snap 80x12) | COMPLIANT |
| Badge left of mode badge without ORCH; alone in corner | without_orch_it_sits_left_of_the_mode_badge, alone_it_takes_the_top_right_corner | COMPLIANT |
| No rule, no badge (render equals baseline) | no_rule_no_badge | COMPLIANT |
| Narrow 0-40: ` LOCAL `, `L`, or absent; never cut; others keep place | a_narrow_pane_gets_one_letter_then_nothing_and_the_others_keep_their_place | COMPLIANT |
| Never displaces batch badge | it_never_displaces_the_batch_badge; the_top_row_with_every_badge_from_20_to_120_columns (snap) | COMPLIANT |
| Any source incl. global switch | project_rule.rs:396-400 (chat_local) | COMPLIANT |
| Follows the folder (/cd) | project_rule.rs:403-405 (chat_local false after move, true back) at app level | COMPLIANT (see S1) |
| Menu mark for a marked chat, picker unchanged | project_mark_tests (a_cloud_row_is_marked..., assignment unchanged), project_rule.rs open_menu test | COMPLIANT |
| Global mark wins; draft swap | the_global_mark_wins..., turning_the_global_switch_on_in_the_draft_swaps_the_mark | COMPLIANT |
| No project rule, no mark | no_project_rule_no_mark | COMPLIANT |
| No mark when global is the source | status_project_local_only is false when the global switch is on (project_rule.rs:359-364); the global mark shows instead | COMPLIANT |
| Statusline project prefix (P1 slice) | not changed here | n/a |

## Docs
- README.md and README.es.md: same sentence added in the same place, same content (badge, `L`, any source, /cd, menu mark, global wins). The "chat badge ... come in later versions" phrase was correctly trimmed in both. In sync.
- CHANGELOG [Unreleased] Added entry matches behavior (badge, `L`, left of ORCH or mode, not displacing batch, goes on /cd, mark only on project-only, global mark wins). Accurate.

## Adversarial review of the named risks
1. LOCAL disappears first on narrow panes: ALLOWED. Spec: `L` with one column, omitted with no room, "MUST NOT displace the mode badge, the ORCH badge or the batch badge". Drawing LOCAL last into the leftover room is exactly that. Tested at 11 and 12 columns.
2. Menu mark not refreshed when focus changes while the menu is open: no scenario requires it (the only mark scenario opens the menu then checks). The requirement text says "While the menu is open over a focused chat", and the menu survives a focus change (app_tests "the_focused_pane_exiting_moves_the_focus_and_keeps_the_menu"), so the mark can be stale until reopen. WARNING W2, not blocking.
3. `Set all tasks` row has no mark: the requirement names "a task row"; the aggregate label (`aggregate_label`) carries no global mark either. Consistent, not a violation. SUGGESTION S2: state this in the spec.

## Issues
CRITICAL: none.

WARNING
- W1: apply-progress.md does not use the strict-tdd "TDD Cycle Evidence" table (no triangulate/safety-net columns). Evidence is still verifiable from the tests.
- W2: menu mark is computed once at `open_menu` (src/app.rs:2794 via `with_project_local(self.status_project_local_only())`), so a focus change with the menu open (src/core/ai/menu.rs `project_local` field) leaves a stale mark. Either document it in the spec or refresh on focus change.

SUGGESTION
- S1: the "Follows the folder" badge scenario is tested through `chat_local` (app level), not as a full render before/after `/cd`; a render-level assertion would close the loop (src/app/app_tests/project_rule.rs:403-405).
- S2: add to the spec that `Set all tasks` is not marked, and that the mark applies to cloud CLI engines only (`is_cloud_cli`, src/core/ai/picker.rs:800), which is the same set refused by the rule today.

## Next
Ready for sdd-archive of P2 (no CRITICAL). P3-P6 tasks remain open by design.
