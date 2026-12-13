---
name: goal-and-stop-rules
description: Goal mode, the stop rules, and the waste flags. Use when running an objective across rounds or when deciding a loop is dead.
verified: 2026-12-12
---

# Goal Mode and Stop Rules

An objective that outlives one plan, and the rules that end a loop before it burns the window. [shelf: harness/modes/kimi-goal-and-plan]

## Goal mode

`:goal <objective>` with a check and a ceiling. Chuma loops. Plan, execute, check. [shelf: harness/modes/kimi-goal-and-plan]

- The check is the first `done_checks` line of the intake that starts with a known program.
- The ceiling is three times the first round's estimate. Three rounds at most.
- Each round is a swarm. When it ends, the check runs in the boss's own tree. A pass ends the goal. A fail plans the next round, and that plan waits for the boss like any other.

## Stop rules

Chuma stops on any of these.

| Rule | Default |
| --- | --- |
| Ceiling reached | Credits, turns, or time from the card |
| No net progress | 3 turns |
| Same error | 3 times |
| Rolling window empty | Park, resume at reset |

On stagnation he files a change proposal with options and their costs. He never burns more to avoid admitting a loop is dead.

## Waste flags

The harness computes these. Chuma's stop rules read the same signals the boss sees in Micromanage. Repeated command. No change across several steps. Same error three times. Overrun past the estimate. Long think with no tool call. Stalled with no heartbeat.
