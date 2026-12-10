# Exploration: agent-profiles (#974)

Copied from engram `sdd/agent-profiles/explore` (2026-12-10).

**What**: Exploration of #974 per-agent profiles. Recommendation: a small `AgentProfile` (name it `Loadout`/`AgentKit`; `Profile` already exists twice: persona in `core/ai/config.rs`, wire in `runtime/chat/ollama.rs`) = families cap (subset), MCP server names (from user config only), context (task note + up to N jail-relative files), no engine in v1.

- Per-chat enforcement only; terminal agents get report-only ("not applied") plus nothing passed.
- Stored per task as a tiny reference (`profile` name or inline caps in `.lzr/tasks.json` `extra`) plus reusable named profiles in USER config (not a repo file: repo files may only tighten, see project-engine-policy D7 and the mcp-servers spec).
- Enforcement chokepoints:
  - `App::offered_families(id)` (`src/app/github.rs:53`): intersect with the chat's profile caps.
  - MCP set in `runtime/chat/external.rs` `Start::run` via `active_servers` (`src/runtime/mcp/active.rs:22`), filtered by pane.
  - Launch in `src/app/tasks/launch.rs` `launch()` / `open_chat_in`.
  - `Toolset::capped` (`src/core/ai/orchestra/mod.rs:137`) is the precedent.
- Effective set = menu ceiling AND profile; show both.
- Overlap with #975 (handoff context): the "extra context" field and the `tasks.json` schema.
- Slices: P1 model + codec + ceiling intersect (~250), P2 chat enforcement families (~250), P3 MCP filter (~300), P4 picker UI + tile (~350), P5 context files + note (~300), P6 named profiles + terminal report (~250).
