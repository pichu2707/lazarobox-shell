# Delta for Agent Tools

## ADDED Requirements

### Requirement: Placeholder restore and forced approval [S3]

Tool calls MUST have vault placeholders restored in their arguments before execution. A call with restored arguments that differ from the received ones, and whose tool can reach the network (run command, MCP, GitHub write), MUST require approval every time, even under auto-approve. See chat-guardrails, "Tool arguments are restored for local execution".

#### Scenario: Forced approval
- GIVEN auto-approve and a `run_command` call containing `[PHONE_1]`
- WHEN it is dispatched
- THEN approval is asked, showing the real number and naming `[PHONE_1]`

#### Scenario: Local file edit
- GIVEN an `edit_file` call whose `old_string` has `[EMAIL_1]`
- WHEN it executes
- THEN `old_string` matches the real email in the file
