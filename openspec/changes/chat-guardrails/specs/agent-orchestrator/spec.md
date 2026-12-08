# Delta for Agent Orchestrator

## ADDED Requirements

### Requirement: Workers share the chat's vault [S4]

On cloud engines the goal, coordinator and worker prompts MUST be masked with the originating chat's vault. Worker outputs and tool arguments MUST be restored. See chat-guardrails, "Orchestra shares the vault".

#### Scenario: Goal masked
- GIVEN the goal `send the report to ana@example.com`
- WHEN a worker is launched on a cloud engine
- THEN its prompt has `[EMAIL_1]`

#### Scenario: Worker output restored
- GIVEN a worker result with `[EMAIL_1]`
- WHEN it is shown
- THEN it shows the real email
