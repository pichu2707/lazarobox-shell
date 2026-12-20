# Proposal: the usage of the agents on the task board

## Why

The owner runs agents of several engines at once and cannot see on `/tasks` whose each one is or what it uses. `/cost` has the figures, but for the past and one screen away.

## What changes

- A row on each tile: provider, model and tokens of that chat since it was opened.
- The header counts the agents of each provider and adds up their tokens, with the dollars claude tells.
- The figures move after each request of a turn where the engine tells them, not only at its end.
- The border of a tile loses the engine, the model and `no loadout`.

## Out of scope

Prices, estimates, usage stored per task, and OxideGate or any other source of figures.

## Risk

A cancelled turn now leaves a `partial` usage record for claude and the local engines, as the ai-usage spec already asked.
