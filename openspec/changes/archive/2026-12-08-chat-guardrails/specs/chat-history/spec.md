# Delta for Chat History

## ADDED Requirements

### Requirement: Originals stored, resume re-masks [S2]

The history DB MUST store originals (user text and restored answers) and the DB format MUST NOT change. Rows written before this change MUST NOT be backfilled or scanned. A resume MUST re-mask from the originals with a new vault. See chat-guardrails, "History keeps originals; no backfill; resume re-masks".

#### Scenario: Stored original
- GIVEN a cloud turn with `ana@example.com`
- WHEN the turn is persisted
- THEN the row has `ana@example.com`

#### Scenario: Old rows
- GIVEN pre-existing rows
- WHEN the app upgrades
- THEN they are not modified
