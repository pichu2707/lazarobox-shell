# Proposal: the tools of the agents on the task board

## Why

The owner sees on `/tasks` whose each agent is and what it costs, but not what it works with: which tools it calls and whether it uses the MCP servers it was given.

## What changes

- A row on each tile with the calls since the chat was opened, by tool and by MCP server.
- What runs now is first and highlighted; a server that nobody called is dim; what failed or was denied is counted apart.
- The runtime tells the app the names of the servers that run for a turn, with the weight of their tools.

## Out of scope

The calls of a terminal agent, the calls of a stored conversation from before it was resumed, and the arguments of a call.
