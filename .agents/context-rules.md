# Context Rules

The boss has had projects blow their context on always-loaded instructions. That is unacceptable here. [shelf: kev/working-rules/token-efficient-agent-context]

## Prompt assembly order

Stable content first so provider prefix caching can hit. Volatile content last. [shelf: skills/prompt-caching]

1. House rules. A small index, about 200 tokens.
2. Role card for the profile on the unit.
3. Role rules.
4. Persona layers, by weight.
5. Unit card or the boss's message.
6. Bookshelf hits. Matched pieces only, capped.
7. Thread history.

Tools are declared per role. A classifier gets no file tools and pays nothing for their schemas. Tool descriptions are short. They are sent on every call.

## Profile layers

| Layer | Loads when | Cap |
| --- | --- | --- |
| Role card | Always | 40 tokens |
| Rules | Always | 200 tokens |
| Style, strengths and habits | `persona_weight` above 0.0 | 120 tokens |
| Backstory | `persona_weight` above 0.5 | 100 tokens |
| Voice | `persona_weight` at 1.0 | 40 tokens |

One line states the weight in words. "Persona influence for this unit, 3 of 10. Role rules always win over character."

## The weight

`persona_weight` runs from 0.0 to 1.0 per unit. Kim sets it. Judgment calls, design taste, and client facing writing run high. Mechanical units run at 0. The boss can override any unit. The ledger records it. [shelf: harness/research/persona-effects]

## Caps

| Thing | Cap | On overflow |
| --- | --- | --- |
| File read | 2,000 lines or 50KB | Returns a range, says what was cut |
| Search results | 100 hits | Says how many were dropped |
| Shell output | 30KB | Keeps head and tail, marks the cut |
| Tool result in history | 16KB | Truncated in the next request, full text on disk |
| Bookshelf piece | 6,000 characters | Split at the source |
| Bookshelf hits per prompt | 3 pieces, 1,200 tokens | Top ranked only |
| Shell history sent to the model | Last 20 turns | Older turns keep only user and assistant text |

## Meter

Every request logs tokens per section. System, profile, tools, bookshelf, history, unit. The statusline shows context used against the model window.

## House rules

This repo's `AGENTS.md` is the index. Topic files load only when a task touches them. The same shape as the boss's plotter repo.

## Compaction

Not in the MVP. When it arrives it may never touch the composer draft or queued messages. A lost giant prompt is the reason. [shelf: kev/machine-and-tools/zcode-cli-lost-input-recovery]
