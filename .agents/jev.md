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

A deterministic pass over every state before it leaves the machine. It blocks or redacts key-shaped strings. Provider key prefixes, long hex and base58 and base64 runs, assignment lines that look like secrets, mnemonic-shaped word lists. Always on. No bypass.

## Where Jev is used

- Loop progress. "Did the last turn move any unit's check closer to passing?"
- Bookshelf re-rank.
- Unit classification when no local model is up.
- First pass review on diffs.
- Any agent, through the `jev` tool.

## Not a rule

A Jev call is a model call. It is cheaper and steadier than a generation turn, still not deterministic. Every call is logged with its questions and outcome so a stable judgment can become a rule. See `determinism.md`.

## Key

`TYPESAFE_API_KEY` in `~/.config/llm/api-keys.env`, beside the others.
