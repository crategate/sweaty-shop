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

Kim flags every `Judge` check at plan time and proposes a command to replace it. The ledger tracks the share of judgment-only units. The trend should go down.

## The judgment ratchet

Every Jev call and every `Judge` check is logged with its input and outcome. Ji-woo's report lists judgments that come out the same way over and over. Those become rules. [shelf: harness/judgment/jev-api]

## Caching

- Provider prefix caching. Stable prompt order, see `context-rules.md`. On Z.ai cached input costs about a quarter of fresh input.
- Memoized tool outputs for identical read-only calls within a run.
- Jev results cached by input hash.

## Never

- Weaken a test to make a unit pass. [shelf: harness/loops/anthropic-long-running-harness]
- Edit the feature list to drop a failing unit.
- Trust an agent's "done" over the check's exit code. [shelf: skills/verification-before-completion]
