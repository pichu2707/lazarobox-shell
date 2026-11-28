# Delta for configuration

Change `chat-write-grant` (the concept is called run auto-apply; the folder keeps its name). Base: `openspec/specs/configuration/spec.md` on origin/main, Requirements `Tools key` and `Approval mode key`. Nothing existing is modified: the requirement below is added after `Approval mode key`. The `Unknown keys in owned tables` list of `ai.tools` gains `review_always` (see the last paragraph). Design D11.

## ADDED Requirements

### Requirement: Review-always key
The table `[ai.tools]` MAY hold `review_always`, a list of strings (default: absent, which is the empty list). Each string is a glob of the same syntax as the model's `glob` tool, matched against the path of a row of a proposed write batch relative to the chat folder: `*` and `?` stay inside one folder, a whole `**` segment crosses folders, `[a-z]` is a class, and case is ignored (`docs/*.md` matches `DOCS/Plan.MD`). While a chat holds run auto-apply (see agent-tools, Chat approval mode, and code-write, Batch review and coverage gate), a batch with at least one row that matches MUST open the review as without auto-apply, and auto-apply MUST stay held. The key only adds: the built-in cases (environment templates, build files, coarse diffs, batches too large to review...) still open the review, and no value removes them. A row that is not below the chat folder has no relative path, so with any pattern set it opens the review.

A string the glob parser refuses (empty, absolute, with a `..` segment, with braces or a backslash, a bad `[...]` class, too complex) is skipped and reported once as `ai.tools.review_always: "<pattern>": <reason>`, where the reason is the parser's own message (`the pattern must be relative to the root`, `the pattern must stay inside the root`, `braces and backslashes are not supported in a pattern`, `the pattern has a bad [...] class`, `the pattern is too complex`, `the pattern is empty`). The other strings of the list still apply. A value that is not a list, or a list with an item that is not a string, reports `ai.tools.review_always: expected a list of strings` once; the strings of a list still apply. The problems follow the `ai.tools.approval` one in the notice order. A non-table `ai.tools` uses the default with the existing `ai.tools: expected a table` problem only. The patterns are compiled when the file is read, and a chat reads them live when a batch is asked, so a saved change applies to the next batch. The key is optional: a file written before it exists reads as before, with no problem. The key is never written by lazarobox. `review_always` is a known key under `ai.tools`: it is not reported by `Unknown keys in owned tables`.

#### Scenario: Absent is the empty list [auto]
- GIVEN a file with no `review_always` under `[ai.tools]`, and a file with no `[ai.tools]`
- WHEN each is parsed
- THEN no pattern applies and no notice is produced

#### Scenario: A list of globs [auto]
- GIVEN `[ai.tools]` with `review_always = ["docs/**", "*.SQL"]`
- WHEN it is parsed
- THEN `Docs/a/b.md` and `dump.sql` match, `src/dump.sql` and `src/a.rs` do not, and no notice is produced

#### Scenario: A bad pattern is skipped and reported [auto]
- GIVEN `review_always = ["/abs", "ok/*", "../x", "a{b,c}"]`
- WHEN the app starts
- THEN `ok/a` still matches, and the notice reports each of the other three once, for example `ai.tools.review_always: "/abs": the pattern must be relative to the root`

#### Scenario: Not a list of strings [auto]
- GIVEN `review_always = "docs/**"` in one file and `review_always = [1, "a/*"]` in another
- WHEN each is parsed
- THEN each reports `ai.tools.review_always: expected a list of strings` once; the first has no pattern and the second still matches `a/x`

#### Scenario: Known key [auto]
- GIVEN `[ai.tools]` with `review_always = ["a/*"]`
- WHEN the app starts
- THEN no `unknown key` notice is produced

#### Scenario: Older build ignores the key [manual]
- GIVEN a file saved with `review_always` and a build without this change
- WHEN it starts
- THEN the notice is `config: unknown key: ai.tools.review_always` and nothing else changes
