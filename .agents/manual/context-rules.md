---
name: context-rules
description: Prompt assembly, the profile layers, the caps, and the meter. Use when adding a prompt section, changing what a profile loads, or asking why something was cut.
verified: 2026-12-12
---

# Context Rules

The boss has had projects blow their context on always-loaded instructions. That is unacceptable here. [shelf: kev/working-rules/token-efficient-agent-context]

## Prompt assembly order

Stable content first so provider prefix caching can hit. Volatile content last. [shelf: skills/prompt-caching]

1. House rules. A small index, about 200 tokens.
2. Role card for the profile on the unit.
3. Role rules.
4. The guide pointer. One line that names the profile's guide on the shelf. The guide never loads.
5. Persona layers, by weight.
6. Unit card or the boss's message.
7. Bookshelf hits. Matched pieces only, capped.
8. Thread history.

Tools are declared per role. A classifier gets no file tools and pays nothing for their schemas. Tool descriptions are short. They are sent on every call.

## Profile layers

| Layer | Loads when | Cap |
| --- | --- | --- |
| Role card | Always | 40 tokens |
| Rules | Always | 200 tokens |
| Guide pointer | A profile names a guide | 30 tokens |
| Style, strengths and habits | `persona_weight` above 0.0 | 120 tokens |
| Backstory | `persona_weight` above 0.5 | 100 tokens |
| Voice | `persona_weight` at 1.0 | 40 tokens |

One line states the weight in words. "Persona influence for this unit, 3 of 10. Role rules always win over character."

## The weight

`persona_weight` runs from 0.0 to 1.0 per unit. Chuma sets it. Judgment calls, design taste, and client facing writing run high. Mechanical units run at 0. The boss can override any unit. The ledger records it. [shelf: harness/research/persona-effects]

## Caps

| Thing | Cap | On overflow |
| --- | --- | --- |
| File read | 2,000 lines or 50KB | Returns a range, says what was cut |
| Search results | 100 hits | Says how many were dropped |
| Shell output | 30KB | Keeps head and tail, marks the cut |
| Tool result in history | 16KB | Truncated in the next request, full text on disk |
| Bookshelf piece | 6,000 characters | Split at the source |
| Bookshelf hits per prompt | 3 pieces, 1,200 tokens | Top ranked only |
| Named unit context | 2,000 tokens by default | Reject before the run |
| Named reference file | 256KiB | Reject before the run |
| Resume capsule | 1,200 tokens | Clip and point to the digest |
| Direct history before compaction | 6,000 estimated tokens | Rebuild capsule and retain recent turns |
| Recent retained direct history | About 3,000 tokens | Complete turns with valid tool pairs |
| Shell history sent to the model | Last 20 turns | Older turns keep only user and assistant text |

## Meter

Every request logs tokens per section. System, profile, tools, bookshelf, history, unit. The statusline shows context used against the model window.

## House rules

This repo's `AGENTS.md` is the index. Topic files load only when a task touches them. The same shape as the boss's plotter repo.

## Compaction

Direct-thread history compacts above 6,000 estimated tokens. The harness rebuilds a resume digest capped at 1,200 tokens, then retains about 3,000 tokens of recent complete turns. Retention backs up to a user-message boundary and preserves every assistant/tool-result pair. Stable rules remain in the system prompt.

Independent units never inherit direct-thread history. Their `context` block names only required shelf pieces, skills, reference files, and dependency result manifests, with a default ceiling of 2,000 tokens. Overflow stops context construction before the run.

Compaction never touches the composer draft, queued messages, focus, input mode, or live-only streaming state. A lost giant prompt is the reason. [shelf: kev/machine-and-tools/zcode-cli-lost-input-recovery]
