---
name: budget
description: Credits, night shift, estimates, the Budget Card, and what a run really costs. Use when pricing work, reading a card, or asking why a unit stopped on spend.
verified: 2026-12-12
---

# Budget

Numbers from the providers' own docs, gathered 2026-12-11. [shelf: harness/providers/zai-coding-plan] [shelf: harness/providers/kimi-api-platform]

## Z.ai credits

```
credits = (input * in_mult + cached_input * cached_mult + output * out_mult) / 10,000
```

| Model | Input | Cached | Output |
| --- | --- | --- | --- |
| GLM-5.4 | 4.6 | 1.1 | 16 |
| GLM-5.3 | 6.9 | 1.7 | 24 |
| GLM-5.3-Flash | 1.15 | 0.28 | 4 |

The Flash numbers are a promo that doubles after 2026-12-24. The multiplier table lives in `config/models.toml`, so the change is a data edit.

| Plan | Credits per rolling 5 hours | Weekly |
| --- | --- | --- |
| Lite | 2,000 | 10,000 |
| Pro | 12,000 | 60,000 |
| Max | 28,000 | 140,000 |

The 5-hour window is rolling. Credit quota resets 5 hours after consumption.

## Night shift

Off peak costs half. Peak is Monday to Friday 14:00 to 18:00 at UTC+8, which is 10pm to 2am in Las Vegas. The Budget Card shows both prices.

## Kimi, pay as you go

The key in use is a Kimi API Platform key. It is metered in dollars and has no rolling window. Its ceiling is the account balance, which the Shop reads from `/v1/users/me/balance`.

Published prices per million tokens for `kimi-k3.1-pro` are input 2.00, cached 0.20, output 10.00, and a 5 minute cache write 2.00. The pricing page never says whether a first-time prompt pays input and the write. The budget assumes both, the higher number, until `models ping` measures a real call against the balance.

A Kimi Code membership key is a different product. `KIMI_CODE_API_KEY` uses the coding endpoint and Moderato model `k3.1-pro`. It meters one quota unit per request. Kimi publishes no numeric plan quotas, so the Moderato rolling-window limits must come from the Kimi Code Console before window parking can apply. [shelf: harness/providers/kimi-code]

## DeepSeek, pay as you go

`DEEPSEEK_API_KEY`, and the balance at `https://api.deepseek.com/user/balance`. Prices per million tokens at peak, from the vendor, 2026-12-12. Off peak is half. The peak is 01:00 to 04:00 and 06:00 to 10:00 UTC, Monday to Friday.

| Model | Input | Cached | Output |
| --- | --- | --- | --- |
| `deepseek-flash` | 0.30 | 0.006 | 1.20 |
| `deepseek-v4-pro` | 1.32 | 0.044 | 3.96 |

Both think by default and take tool calls. With tools on the reasoning of every earlier assistant turn goes back in the next request, so each carries `reasoning_every_turn`. Both pinged live on 2026-12-12.

## Estimates

A unit's size class gives token estimates. The ledger replaces them with the real average per kind once there is history.

| Size | Input | Cached | Output |
| --- | --- | --- | --- |
| S | 8,000 | 2,000 | 800 |
| M | 25,000 | 5,000 | 1,500 |
| L | 60,000 | 15,000 | 4,000 |

Effort scales the output estimate. `low` 0.5x, `high` 1x, `max` 2x.

## Budget Card

Everything the boss needs to approve a spend, nothing else.

- Estimated credits per model, and the total.
- Estimated dollars per pay as you go model, kept apart. A credit is never compared to a dollar.
- Each total as a percent of the rolling 5-hour quota and of the weekly quota. A money provider is a percent of its balance.
- When each window resets.
- The night shift price.
- Which units pause at reset and resume after.
- The ceiling in credits, dollars, turns, and time.

Worked example. 60 units at 25K input, 5K cached, 1.5K output on GLM-5.4 is 867 credits. 7.2 percent of a Pro 5-hour window.

## Usage ledger

`~/.local/share/sweatshop/usage.jsonl`. One line per model call with its usage, charge, provider, and time. The rolling windows are computed from it. It is a local count. Where a provider publishes a quota or balance endpoint, read that instead.

## What a run really costs

Measured on three live orders, 2026-12-12, a Saturday at the off peak price.

| Model | Role | Turns a run | Credits a run | Credits a turn |
| --- | --- | --- | --- | --- |
| GLM-5.3-Flash, high | contractor | 5.5 | 1.70 | 0.31 |
| GLM-5.4, high | Chuma | 2.5 | 5.35 | 2.14 |
| GLM-5.4, high | reviewer | 6.1 | 13.05 | 2.13 |

GLM-5.4 costs seven times Flash a turn, because it reasons in output tokens. The size table in `router.toml` and `output_factor` in `models.toml` are set from these numbers, and a router test holds them to it. A gate review on GLM-5.4 cost more than the work it reviewed, so the lead gate is a first pass review now and Flash takes it. Peter and Vex keep their own kinds and floors.

## Ceilings

- Per unit. `max_turns`, default 12, and a charge cap at 150 percent of the estimate. Overrun raises a flag. This is fair only while the estimate is true.
- Per Work Order. The ceiling on the card. Chuma stops there.
- Per goal. The same, plus turns with no progress. See `work-modes.md`.
