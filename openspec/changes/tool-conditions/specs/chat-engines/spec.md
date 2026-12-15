# Delta for Chat Engines

## Base of this delta

This delta targets `openspec/specs/chat-engines/spec.md` as it stands on main at 88af70b7. The MODIFIED block is a full copy of "End-of-turn step check [S4]" (lines 1675-1711). The changes are: a push is a step of the check (the first list of steps, and the two sentences that follow "or a refusal the tools produced"), and a result that starts with `refused: ` counts as a refusal while one that starts with `unconfirmed: ` counts as done. Two more rules are added: `result dropped:` and `the tool failed` count as done for the commit and push steps only, and a push in `run_in_pane` shows the push step. The acceptance sentence and the scenario "Measured acceptance" keep the original rule for the original slice and gain the owner's exception of 2026-12-15 for a later correctness fix (no rise is needed); the same exception is added to `local-model-eval` in this change. Slice tag: [S1] (PR 1 of `tool-conditions`).

## MODIFIED Requirements

### Requirement: End-of-turn step check [S4]
Before the Ollama or llama.cpp tool loop ends a turn that offered tools and ended on a reply with no structured tool call, the loop MUST compare what the user asked or what the answer claims against the tool exchanges of the turn ("claimed vs shown"). When the answer claims a step that no tool result of the turn shows (a file created, a test run, a commit made, a push made), or when the user's request names a step that no exchange shows and the answer does not ask the user for something it could decide itself, the loop MUST send one more request in the same turn, carrying the reply as plain assistant text and then a user message that names the missing step and tells the model to call its tool now, or to say plainly that it did not do it. The pane MUST get a system line saying that the model claimed or left a step undone and was asked to go on. The check MUST share the single reminder of the turn with the announced-step, empty-answer and unfinished reminders (see "A next step announced in prose gets one reminder"), MUST count toward the turn's request cap, MUST NOT happen in the retry without tools, MUST NOT happen in a turn without tools, and MUST NOT run a tool or turn any text into a call. The check MUST be a pure function of the user's request, the answer text and the exchanges (no model call, no I/O). A clarifying question is never a reason for the check to fire, and the check MUST NOT fire for an answer that ends with a question or that is a refusal the tools produced. An exchange shows a step only when the call ran: a result that starts with `refused: ` or `denied: ` or is another recognized refusal or failure MUST NOT show it, so a refused push (a rejected push is a refusal too), or a refused batch of files, does not count as done. A result that starts with `unconfirmed: ` MUST show the step as done, and `unconfirmed: ` MUST NOT be in the list of refusals, so the check never tells the model to call the tool of a commit or push that may exist. A result that does not clearly say it failed MUST show the step as done (the check reads result text only, and a call that ran is a normal result). For the commit and push steps only, a result that starts with `result dropped:` or `the tool failed` MUST show the step as done, because both can follow a call that ran; for every other step, and for the eval scorer, they stay refusals. A push made with `run_in_pane` MUST also show the push step: the command, read as words (a backslash before a line break joins the lines; split on whitespace, `& | ; ( ) { }`, quotes and backticks), holds the word `git` or a path ending in `/git` and later the word `push`, was not refused, and has no `--dry-run` after that `push` in the same segment (a segment ends at `& | ;` or a newline). `-n` does not exclude it, and `git stash push` or `echo git push` may count: losing a claim is the safe direction. A bare first-person push claim (`i pushed`, `i've pushed`, `i have pushed`, `he pusheado`, with `just` or `finally` allowed in it) MUST count only when it starts a comma clause and what follows is the end of the clause, a git object or a git target. A negation at the start of a request clause (`don't`, `do not`, `never`, `no`, `not`, `sin`, `nunca`) MUST cover a clause that a joining word (`and`, `or`, `nor`, `y`, `o`, `ni`) adds, in the same breath or after a comma, and MUST end at any other comma, at `then`, at a contrast word (`just`, `only`, `but`, `solo`, `pero`) and at the end of the sentence. A push claim whose sentence says `already`, `ya`, `failed`, `rejected`, `refused`, `falló`, `rechazado` or `rechazada` MUST NOT count (an earlier push, or one that says it failed). Shell aliases such as `g push` cannot be read. Known limit: a negated list of commas ("don't commit, push, or run the tests") asks for what follows its first comma. The step check MUST follow these rules from the first slice on, and MUST NOT depend on a later slice marking push timeouts. The slice is accepted only by the acceptance rule of `local-model-eval` (C1, C2): if the numbers do not rise, the slice is not shipped. Exception (owner decision, 2026-12-15): a later correctness fix to the step check, such as the one of `tool-conditions`, MUST attach a before and after table for the accepted set (`qwen2.5:7b`, `qwen2.5-coder:14b`, `qwen3:14b`) and is accepted when no combination that passes drops below 4 of 5; a rise is not required for it.

#### Scenario: Claimed commit not shown [auto]
- GIVEN tools on and a reply that says the commit was made while no commit exchange exists in the turn
- WHEN the loop reads the reply
- THEN one more request carries the check reminder naming the commit, tools still offered, and the call the model makes after it runs

#### Scenario: Requested pytest not run [auto]
- GIVEN a request that asks to run pytest and a reply with no exchange that ran it, without a question
- WHEN the loop reads the reply
- THEN one more request carries the check reminder naming the test run

#### Scenario: Everything shown [auto]
- GIVEN a reply that claims a file and a commit and exchanges that show both
- WHEN the loop reads it
- THEN the turn ends with `Done` after one request

#### Scenario: Shares the single reminder [auto]
- GIVEN a turn that already got a reminder of the "next step" requirement, and a later reply that fails the check
- WHEN the loop reads it
- THEN no further reminder is sent and the turn ends after two requests

#### Scenario: Question or no tools [auto]
- GIVEN a reply that ends with a question, and a turn without tools
- WHEN the loop reads each
- THEN neither gets the check reminder

#### Scenario: Never turns text into a call [auto]
- GIVEN a reply whose text holds a JSON call to the commit tool and no commit exchange
- WHEN the loop reads it
- THEN no tool runs from that text and at most the one reminder is sent

#### Scenario: Measured acceptance [manual] [S4]
- GIVEN the S4 PR
- WHEN it is reviewed
- THEN it attaches a before and after table of the accepted set that raises the score and lowers no combination below 4 of 5

#### Scenario: Measured acceptance of a correctness fix [manual] [S1]
- GIVEN a later correctness fix to the step check (PR 1 of `tool-conditions`)
- WHEN it is reviewed
- THEN it attaches a before and after table of the accepted set, and it is accepted when no combination that passes drops below 4 of 5, with or without a rise

#### Scenario: A refused push then "I pushed it" [auto] [S1]
- GIVEN an exchange whose `git_push` result starts with `refused: ` and a reply that says the branch was pushed
- WHEN the loop reads the reply
- THEN one more request carries the check reminder naming the push, and the pane gets the system line

#### Scenario: A requested push that was refused [auto] [S1]
- GIVEN a request that asks to push the branch, a `git_push` exchange that starts with `refused: ` and a reply with no question
- WHEN the loop reads the reply
- THEN one more request carries the check reminder naming the push

#### Scenario: Unconfirmed counts as done [auto] [S1]
- GIVEN a `git_push` exchange whose result starts with `unconfirmed: ` and a reply that says the push was made, and the same with `git_commit`
- WHEN the loop reads each reply
- THEN the turn ends with `Done` after one request and no reminder is sent

#### Scenario: A good push counts [auto] [S1]
- GIVEN a `git_push` exchange whose result says the push succeeded, and one whose result says it is up to date, and a reply that says it was pushed
- WHEN the loop reads each reply
- THEN no reminder is sent

#### Scenario: A result that does not say it failed counts as done [auto] [S1]
- GIVEN a `git_push` exchange whose error text has no known refusal or `refused: ` or `unconfirmed: ` start (for example a timeout notice from before `unconfirmed` is returned for it) and a reply that says the push was made
- WHEN the loop reads the reply
- THEN no reminder is sent, so the check never invites a second push

#### Scenario: A dropped result after a commit or push [auto] [S1]
- GIVEN a `git_commit` exchange, and in another run a `git_push` exchange, whose result starts with `result dropped:` or `the tool failed`, and a reply that says it was done
- WHEN the loop reads each reply
- THEN no reminder is sent; for a file write or a test run the same results still count as refusals

#### Scenario: A push made in a pane [auto] [S1]
- GIVEN a `run_in_pane` exchange whose command is `git push`, `git -C '/my repo' push`, `sudo git push`, `/usr/bin/git push`, `(git push)`, `ssh host 'git push'` or `git commit -n -m x && git push`, not refused, and a reply that says the branch was pushed
- WHEN the loop reads the reply
- THEN no reminder is sent
- AND for `git push --dry-run`, `make push` and `git pushd` the reminder is sent

#### Scenario: A bare first-person push needs a git object [auto] [S1]
- GIVEN the replies "I pushed back on that idea", "I pushed the stash", "I pushed it onto the stack" and "After I pushed, CI ran"
- WHEN the loop reads them with no push result
- THEN no reminder is sent; for "I pushed" and "I just pushed it" the reminder is sent, and for "I already pushed it", "ya he pusheado la rama", "The branch has been pushed already", "I pushed it, but it failed" and "He pusheado la rama pero falló" it is not

#### Scenario: A negation covers what a joining word adds [auto] [S1]
- GIVEN the requests "Don't commit and push", "sin commit ni push" and "no hagas commit, ni push"
- WHEN the loop reads them with no result
- THEN no reminder is sent
- AND for "no, commit it", "no, run pytest", "don't push, commit" and "don't change anything else, commit" the reminder names the commit or the test run, as before this change

#### Scenario: A refused batch is not a written file [auto] [S1]
- GIVEN a `propose_batch` exchange whose result starts with `refused: ` (a path changed since the review, nothing written) and a reply that claims the file was created
- WHEN the loop reads the reply
- THEN one more request carries the check reminder naming the file write
