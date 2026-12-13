---
name: router
description: How the router picks a model and an effort per unit, from priors, the results ledger, and headroom. Use when a unit went to the wrong model, when adding a model, or when reading a routing flag.
verified: 2026-12-12
---

# The Router

A pure function of the unit and the ledgers. No profile owns a model, and money is last. [shelf: kev/working-rules/no-research-subagents] is the reason failover exists.

## Router

A pure function. Inputs are the unit kind, size class, risk flags, an estimate of input tokens, and budget headroom per provider.

1. Candidates are every configured model paired with each effort it accepts.
2. Predicted pass rate per model for the kind. From the ledger once that model and kind have `min_samples` results, otherwise from `router.toml` priors.
3. Drop candidates under the kind's confidence floor.
4. Cost each candidate, size estimate times the model's multipliers, times the effort factor, times the night shift discount when it applies.
5. Pick the cheapest. Ties go to the lower effort.
6. If nothing clears the floor, take the highest predicted pass and flag the unit.

Provider headroom counts. A provider past 90 percent of its rolling window is skipped unless every provider is there.

Money is last. Subscription credits are already paid for. A pay as you go model is picked only when no subscription model clears the floor, when their windows are spent, or when the boss names it. Credits and dollars are never converted into each other.

### Priors, from vendor docs

| Model | Default for | Why |
| --- | --- | --- |
| GLM-5.4 | Long reasoning, plans, security analysis | Newest flagship. Two thirds of GLM-5.3's credits. Prone to long thinking, so capped |
| GLM-5.3 | Nothing by default | Best published security numbers. 1.5x the credits of 5.4 |
| GLM-5.3-Flash | Classify, extract, summarize, small edits, first pass review, screenshots | About a quarter of 5.4's credits during its promo. Multimodal |
| Kimi Code `k3.1-pro` | Moderato subscription units, 256K context | Thinking only. Routed per unit and available to swarms once `KIMI_CODE_API_KEY` is set |
| Kimi Platform `kimi-k3.1-pro` | Hardest problems, 1M context, last resort | 3T-class, thinking only. Pay as you go at $2 in and $10 out per million |
| DeepSeek Flash | Nothing by default | Priors from no benchmark. The ledger corrects them |
| DeepSeek V4 Pro | Nothing by default | The same. Pay as you go |
| Local | Intern grade units | Zero credits, most deterministic |

A model can clear a floor through its effort. Flash meets the `code` floor at `max` and nowhere else, so a medium code unit goes to Flash at max. The router balances the pass against the output each effort writes, and `output_factor` in `models.toml` says how much a model thinks.

Sources. [shelf: harness/models/glm-5.4] [shelf: harness/models/glm-5.3] [shelf: harness/models/glm-5.3-flash] [shelf: harness/providers/kimi-api-platform]

### Failover

When a rolling window runs out the router moves work to the next provider that clears the floor. Pay as you go counts, and it spends real money, so the Budget Card says so before it happens. [shelf: kev/working-rules/no-research-subagents] is the reason. Agents died on provider limits mid-run.

## Ledger

`ledger.jsonl`. One line per finished run. Model, effort, kind, charge, persona weight, command or judged check, attempt, and pass state. Ji-woo's report shows pass rate and cost per model per kind.

`sweatshop memory ratchet` adds first-attempt pass rate, judged-check share, credits per first-attempt pass, worker-question trends, and Jev cache use across the ledger and shifts. Repeated evidence produces proposals only. Router changes still come from versioned priors and measured outcomes with boss approval.
