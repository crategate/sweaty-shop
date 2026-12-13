---
name: principles
description: The eleven principles, what each one forces, and the shop vocabulary. Use when a decision needs a principle behind it or a term needs its exact meaning.
verified: 2026-12-12
---

# Principles

The boss set these on 2026-12-11. Each one forces a mechanism. None is decoration.

| # | Principle | What it forces |
| --- | --- | --- |
| 1 | **Speed** | Event driven rendering, no polling loop. Model deltas coalesce to one frame per wake. Every web call has a hard deadline. |
| 2 | **Verifiability** | Every unit states its check before it starts. Nothing is done until the check passes. |
| 3 | **Clarity before cost** | No plan is priced or assigned until the goal is clear. The clarity gate is a data check, zero open questions. |
| 4 | **Atomize to intern level** | Every idea, goal, and plan gets broken into small pieces a cheap contractor can do, where another agent can tell whether it is done. |
| 5 | **Move toward determinism** | Prefer a rule, a parser, or a script over a model call. See `determinism.md`. |
| 6 | **Hands off the keyboard** | In INSERT, no async event changes the mode, moves focus, drops or rebinds a key, or covers the composer. See `views-and-hotkeys.md`. |
| 7 | **Spend is approved, then hands off** | Nothing runs outside an approved budget. Inside an approved work order agents never prompt. See `work-modes.md`. |
| 8 | **Context is a budget** | Only relevant context loads, in layers, on demand. Every prompt is metered. See `context-rules.md`. |
| 9 | **Attention is earned** | Motion and flash only where something changed. The rest is still and dim. See `attention-and-motion.md`. |
| 10 | **Cutthroat on waste** | Loops that stop progressing get stopped. Every budget has a ceiling. Chuma owns this. |
| 11 | **Reversible and named** | Checkpoints per unit, append-only event log, profiles and keymaps are data files. Names are literal in the UI and config. |

## What the boss corrected

- "Intern level work at machine speed with no pushback" is not a principle. It describes principle 4, the goal of atomization.
- "Reversible actions never prompt" was rejected. The boss does not want agents running off and burning tokens unverified. Principle 7 replaced it.
- No profile owns a model or an effort level. Routing is per unit, from data. See `staff-and-routing.md`.

## Vocabulary

Every term is literal in the UI and in the config.

| Term | Meaning |
| --- | --- |
| Boss | The user |
| Staff | Named profiles. Each carries an equity line as flavor |
| Contractor | Nameless agent, badge `C-001` up, no persona. Most of the work |
| Shift | One session. Persisted, resumable |
| Unit | One small piece of work with one outcome and one check |
| Work Order | Chuma's plan. A list of units with dependencies |
| Budget Card | The price of a Work Order, in credits, before approval |
| Sign-off tray | Where permission requests wait for the boss |
| Asking | An agent raised a question mid-work and went on with its default. Nothing waits on it |
| Timecard | Tokens in, tokens out, elapsed time, per agent |
| Shop Floor | The right gutter. One row per agent |
| Desk | The main conversation area |
| Catwalk | Every active agent as a live tile |
| Micromanage | One agent at full detail |
| Sweat | Reasoning effort. `low`, `high`, `max` |
| Night shift | Off-peak hours, half credits on Z.ai |
| Bookshelf | The library of books the agents read from |
| Guide | A profile's own chapter on the shelf. How that member works, delegates, and hands off. Opened, never loaded |
| Journal | The rolling record of shifts, written from the logs by a script. Read when a task needs history |

Sources. [shelf: sweaty-shop/decisions/sweaty-shop-design-principles], [shelf: kev/working-rules/kev-rejected-jev-at-sweaty-shop-kickoff] for the right-sized instinct.
