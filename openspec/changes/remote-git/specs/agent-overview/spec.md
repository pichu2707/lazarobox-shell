# Delta for Agent Overview

Slice tag: S5.

## ADDED Requirements

### Requirement: Remote git asks are shown, never answered, in the panel
A pending `git_fetch`, `git_pull` or `git_push` ask of an agent MUST make its row `waiting` and MAY show the sanitized summary (tool, redacted host, branch). Its ask kind MUST need the full view: `y` and `n` on that row MUST leave the ask pending, write nothing and show the full-view notice naming `Enter` to jump to the chat. The rule MUST come from the ask kind, not from a flag.

#### Scenario: y refused on a remote ask [S5, auto]
- GIVEN a selected waiting row whose ask is `git_push`
- WHEN `y` is pressed
- THEN the ask stays pending, nothing runs and the notice says it needs the full view in the chat

#### Scenario: n refused on a remote ask [S5, auto]
- GIVEN the same row
- WHEN `n` is pressed
- THEN the ask stays pending and the same notice shows

#### Scenario: Summary has no credentials [S5, auto, TestBackend + insta]
- GIVEN an `origin` URL with userinfo
- WHEN the row is rendered
- THEN the host and branch show and the userinfo does not
