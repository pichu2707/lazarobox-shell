# Delta for Agent Tools

## ADDED Requirements

### Requirement: Placeholder restore and forced approval [S3]

Tool calls MUST have vault placeholders restored in their arguments before execution, on cloud turns only (a local turn writes the literal placeholder). A `memory_note` on a cloud turn holding a known placeholder MUST be refused with a tool error and a `memory note refused: …` System line. A call with restored arguments that differ from the received ones, and whose tool can reach the network (run command, MCP, GitHub write), MUST require approval every time, even under auto-approve. See chat-guardrails, "Tool arguments are restored for local execution".

#### Scenario: Forced approval
- GIVEN auto-approve and a `run_command` call containing `[PHONE_1]`
- WHEN it is dispatched
- THEN approval is asked, showing the real number and naming `[PHONE_1]`

#### Scenario: Local file edit
- GIVEN an `edit_file` call whose `old_string` has `[EMAIL_1]`
- WHEN it executes
- THEN `old_string` matches the real email in the file
