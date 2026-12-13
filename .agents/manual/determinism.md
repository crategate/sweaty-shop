---
name: determinism
description: The ladder from a type down to a cloud model turn, and the judgment ratchet. Use when a check is only an opinion, when a judgment repeats, or when a script could replace a call.
verified: 2026-12-12
---

# Determinism

LLMs are non-deterministic and expensive. Anything that can become more deterministic gets pursued, proposed, and integrated. The boss's guiding principle, 2026-12-11.

## The ladder

Climb down it whenever possible.

1. A type, a parser, or a schema. Wrong input cannot exist.
2. A pure function over data. Same input, same output.
3. A script or a command. Tests, lints, type checks.
4. A pinned local model at temperature 0. Repeatable and free.
5. Jev. Cheap calibrated judgment. Still a model call.
6. A cloud model turn. Last resort, and always capped.

## What is deterministic here

- The router. A pure function of unit kind, size, risk, priors, ledger, and budget headroom.
- Budget math. Credits from published multipliers.
- Stop counters. Turns, repeats, credits.
- Replay. The event log reduces to the same state every time.
- Work Order validation. Schema, unique ids, dependencies exist, the graph is acyclic, every unit has a check.
- The clarity gate. Passes when the intake has zero open questions.
- The secret scrubber. Patterns, not judgment.
- Bookshelf search. Lexical scoring, no embeddings.

## Checks

Every unit has exactly one.

- `Command`. An argv and a cwd. Exit 0 passes. This is the target.
- `Judge`. A written criterion a reviewer reads. This is a fallback and is flagged in the plan.

Chuma flags every `Judge` check at plan time and proposes a command to replace it. The ledger tracks the share of judgment-only units. The trend should go down.

## The judgment ratchet

Every Jev event records its scrubbed atomic questions, available outcomes and confidence, cache state, content hash, unit kind, and optional charge. Raw Jev state is never logged. Unit outcomes record command versus judged checks, attempt, pass state, model, effort, persona, and charge.

`sweatshop memory ratchet` measures first-attempt passes, judged-check share, credits per pass, questions, resolutions, and Jev cache use. Three matching Jev questions, `NOTES:` lines, or unresolved questions produce a proposal with evidence, expected saving, failure risk, and `status: proposed`. Debrief embeds the same proposals.

Ji-woo ranks the evidence. Chuma prices implementation. The boss approves a rule, script, template, routing experiment, or context-contract change. Reviewed proposals may be filed at `sweaty-shop/ratchet`; the report never promotes itself. [shelf: harness/judgment/jev-api]

## Caching

- Provider prefix caching. Stable prompt order, see `context-rules.md`. On Z.ai cached input costs about a quarter of fresh input.
- Memoized tool outputs for identical read-only calls within a run.
- Jev results cached by input hash.

## Never

- Weaken a test to make a unit pass. [shelf: harness/loops/anthropic-long-running-harness]
- Edit the feature list to drop a failing unit.
- Trust an agent's "done" over the check's exit code. [shelf: skills/verification-before-completion]
