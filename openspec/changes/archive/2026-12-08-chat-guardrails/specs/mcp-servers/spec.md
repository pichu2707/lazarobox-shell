# Delta for MCP Servers

## ADDED Requirements

### Requirement: MCP results pass the guard [S3]

MCP tool results MUST be masked by the egress guard (secrets and personal data) before reaching a cloud engine, in addition to the exact-env-value redaction. Local engines MUST receive them unchanged.

#### Scenario: Cloud
- GIVEN an MCP result containing `ana@example.com`
- WHEN the next cloud turn is built
- THEN it contains `[EMAIL_1]`

#### Scenario: Local
- GIVEN the same result on a local engine
- WHEN the turn is built
- THEN it is unchanged
