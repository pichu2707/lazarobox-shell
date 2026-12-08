# Delta for Chat Engines

## ADDED Requirements

### Requirement: Every cloud turn passes the guard [S1]

Every cloud turn, from the chat, workers and side runs, MUST pass the egress guard before `Adapter::build`/`build_with`. Local-only mode MUST keep refusing cloud independently; the guard never fires there.

#### Scenario: Cloud turn guarded
- GIVEN a cloud engine turn with a secret in the history
- WHEN the request is built
- THEN the guard has run and the secret is absent

#### Scenario: Local-only mode
- GIVEN local-only mode with a cloud engine selected
- WHEN a turn is sent
- THEN it is refused as today and the guard is not invoked
