# Delta for Local Model Eval

## Base of this delta

This delta targets `openspec/specs/local-model-eval/spec.md` as it stands on main at 88af70b7. The MODIFIED block is a full copy of "Pass rule and acceptance rule [S1; applied by S2-S5]" (lines 103-139). One narrow exception is added so that this spec and "End-of-turn step check" in `chat-engines` do not contradict each other (owner decision, 2026-12-15): a later correctness fix to the step check is accepted without a rise. Everything else, including every scenario, is unchanged. The exception is the sentence beginning "Exception:" and the scenario "A correctness fix needs no rise".

## MODIFIED Requirements

### Requirement: Pass rule and acceptance rule [S1; applied by S2-S5]
A model x task combination is measured over 5 runs and passes at 4 of 5 passed runs (C2). A run that takes more than 10 minutes of turn time counts as a failed run, whatever it produced (C8); otherwise time does not decide a pass. A change is accepted only if (1) at least one model x task combination raises its pass count, and (2) no combination drops below passing, that is, below 4 of 5. A move from 5 of 5 to 4 of 5 on a combination that still passes does not count as lowering (C9). When a result is borderline (a combination whose pass count moves onto or off exactly 4 of 5 between the two tables; a combination that stays at 4 of 5 is not borderline), the 5 runs of that combination MUST be repeated before deciding, and the repeated result decides. The accepted set of models is `qwen2.5:7b`, `qwen2.5-coder:14b` and `qwen3:14b`; `qwen3:14b-nothink` and smaller models are informative and never block acceptance. Every slice after S1 MUST attach a before and after table for the accepted set (see Score table); S1 attaches the baseline and is accepted without a comparison, because it changes no behaviour (C1). Exception: a later correctness fix to the end-of-turn step check (see "End-of-turn step check" in `chat-engines`) MUST still attach a before and after table for the accepted set, and is accepted when no combination that passes drops below 4 of 5; a rise in some combination is not required for it. The borderline repeat still applies to it.

#### Scenario: Pass at 4 of 5 [auto]
- GIVEN five run results for a combination, four passed
- WHEN the combination is judged
- THEN it passes, and with three passed it fails

#### Scenario: Over ten minutes fails [auto]
- GIVEN a run that satisfied every step but took 10 minutes and 1 second
- WHEN it is judged
- THEN it counts as a failed run; a run of exactly 10 minutes is judged by its steps

#### Scenario: Acceptance raises without lowering [auto]
- GIVEN a before table and an after table
- WHEN acceptance is evaluated
- THEN it is accepted when some combination gained passes and none fell below 4 of 5, and refused when any combination fell below 4 of 5 even if another rose

#### Scenario: Noise inside the passing band [auto]
- GIVEN a combination that went from 5 of 5 to 4 of 5 and one other that rose
- WHEN acceptance is evaluated
- THEN the 5 to 4 move is not a lowering and the change is accepted

#### Scenario: Borderline repeats [auto]
- GIVEN a combination at exactly 4 of 5 in the after table and 5 of 5 before, or 3 of 5 before and 4 of 5 after
- WHEN acceptance is evaluated
- THEN the evaluation reports that the 5 runs of that combination must be repeated before a decision

#### Scenario: Borderline rise is repeated even when another combination rose [auto]
- GIVEN a combination that rose from 3 of 5 to 4 of 5 and another that rose clearly
- WHEN acceptance is evaluated
- THEN the 5 runs of the borderline combination must still be repeated; a 5 to 4 move beside a clear rise stays noise (accepted)

#### Scenario: Missing combination is reported [auto]
- GIVEN an accepted-set combination in the before table and not in the after table
- WHEN acceptance is evaluated
- THEN it is refused and names that combination as missing

#### Scenario: A correctness fix needs no rise [auto]
- GIVEN a before and an after table of a correctness fix to the step check in which no combination gained passes and none that passed fell below 4 of 5
- WHEN acceptance is evaluated for that fix
- THEN it is accepted, and when any passing combination fell below 4 of 5 it is refused
