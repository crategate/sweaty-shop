---
name: jev
description: The Jev client, the scrubber, and the rules for a good question. Use when calling Jev, writing a question for it, or deciding between a rule, a judgment, and a model turn.
verified: 2026-12-12
---

# Jev

Cheap calibrated judgment from TypeSafe, available to every agent at all times. [shelf: harness/judgment/jev-api]

## Transport

A native Rust client in core. It calls the same HTTP API the boss's existing scripts wrap, `https://api.typesafe.ai/v1/systemone`. No subprocess, no MCP handshake.

- One shared connection pool.
- One call is one state plus many atomic questions, evaluated in parallel.
- Results cached by input hash.
- Two second timeout. A miss never blocks an agent. The tool returns "Jev unavailable" and the agent moves on.
- No approval needed. It is read-only judgment.

## Request

```json
{ "model": "jev-latest", "state": "<text, JSON, or image>", "questions": [ ... ] }
```

Primitives. Choice returns a pick with probabilities. Score returns a graded score. Noul returns 0 to 1 on a statement.

## Rules

- One well-scoped thing per question. Combine the results in code.
- Confidence near 0.5 is a coin flip. Say so, do not act on it.
- Strong hints, not proof. On security or money, verify with a real read.
- Skip self-referential checks such as "is my plan OK". Get to the deliverable. [shelf: kev/working-rules/kev-rejected-jev-at-sweaty-shop-kickoff]

## The scrubber

Two passes over every state, and nothing skips either.

1. **By value.** A state that holds one of the keys loaded from `~/.config/llm/api-keys.env` is refused outright, before it is cached, scrubbed, or sent. The shape does not matter.
2. **By shape.** What is left is scrubbed. Provider key prefixes, private key blocks, raw 64 byte key arrays, signed tokens, assignment lines that name a credential, and hex runs of forty or more.

The shapes it does not know yet are a base58 run, a bare base64 blob, and a mnemonic. A key in one of those shapes that is not in the key file would pass. That is an open item at `sweaty-shop/ratchet`, and Vex owns the call on the patterns.

## Where Jev is used

- Loop progress. "Did the last turn move any unit's check closer to passing?"
- Bookshelf re-rank.
- Unit classification when no local model is up.
- First pass review on diffs.
- Any agent with the capability, through the `jev` tool. Every member of staff has it. Direct and swarm contractors carry it beside `question` in the lean tool set.

## The duty

Every agent that asks Jev is looking for the call it will never have to ask again.

- Ask one atomic question. Combine the answers in code.
- A coin flip goes to the boss as a trade-off. It is never a verdict.
- The same scrubbed question three times is a rule candidate. `sweatshop memory ratchet` counts it and produces a proposal with evidence and risk. Review it before filing at `sweaty-shop/ratchet`.
- Never a self-referential question. "Is my plan OK" costs a call and settles nothing.

## Not a rule

A Jev call is a model call. It is cheaper and steadier than a generation turn, still not deterministic. Each event records scrubbed questions, available numeric outcomes and confidence, cache state, content hash, unit kind, and optional charge. Raw state never enters the log. See `determinism.md`.

## Key

`TYPESAFE_API_KEY` in `~/.config/llm/api-keys.env`, beside the others.
