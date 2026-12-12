# Staff and Routing

No profile owns a model or an effort level. The router picks per unit, from data. The boss was firm on this.

## Staff

| Id | Name | Role | One line |
| --- | --- | --- | --- |
| `kim` | Kim | Shop Foreman | Turns a raw gist into work plans. Prices them. Runs loops and swarms. Kills anything that stops paying for itself |
| `michael` | Michael | Design Systems Lead | Owns the design system. Every screen is a component that scales |
| `zelda` | Zelda | Designer | View by view. Ships bold and fast |
| `dot` | Dot | Designer | View by view. 8px grid perfectionist |
| `jiwoo` | Ji-woo | Data Scientist | Keeps the ledger that decides which model gets which job |
| `grace` | Grace | Developer | Boring reliable code, always has a rollback plan |
| `frankie` | Frankie | Developer | Fastest hands in the Shop |
| `iris` | Iris | Developer | Loudest voice in code review |
| `peter` | Peter | QA Lead | Total prick, great at his job. Every polished feature lands on his desk |
| `vex` | Vex | Security Lead | Elite hacker. Finds the cheap vulnerability in a rushed deliverable |

Shop lore. The dev team is three women hired on Ji-woo's data. The first man developer hire is still an open req.

Contractors are nameless, numbered `C-001` up, and do most of the work. [shelf: sweaty-shop/decisions/sweaty-shop-design-principles]

## Profile file

One TOML per staff member in `staff/`. Firing deletes the file.

```toml
id = "kim"
name = "Kim"
role = "foreman"
title = "Shop Foreman"
equity = "1.5%, 90% unvested, clawback on termination"
tagline = "Cuts scope. Counts credits."
covers = []                  # roles this profile can pivot into
capabilities = ["read", "search", "bookshelf", "jev", "workorder"]

[card]                       # always loaded
one_line = "..."
done_means = "..."

[rules]                      # always loaded, role specific
["..."]

[style]                      # persona weight above 0.0
strengths = ["..."]
habits = ["..."]

[backstory]                  # persona weight above 0.5
text = "..."

[voice]                      # persona weight at 1.0
text = "..."
```

Capabilities. `read`, `write`, `shell`, `web`, `search`, `bookshelf`, `jev`, `workorder`, `dispatch`. A tool outside the capability set does not exist for that profile.

## Persona weight

0.0 to 1.0 per unit. Which layers load follows `context-rules.md`. The ledger records the weight so Ji-woo can correlate it with outcomes.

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
| Kimi `k3.1-pro` | Hardest problems, 1M context, last resort | 3T-class, thinking only. Pay as you go at $2 in and $10 out per million |
| DeepSeek Flash | Nothing by default | Priors from no benchmark. The ledger corrects them |
| DeepSeek V4 Pro | Nothing by default | The same. Pay as you go |
| Local | Intern grade units | Zero credits, most deterministic |

A model can clear a floor through its effort. Flash meets the `code` floor at `max` and nowhere else, so a medium code unit goes to Flash at max. The router balances the pass against the output each effort writes, and `output_factor` in `models.toml` says how much a model thinks.

Sources. [shelf: harness/models/glm-5.4] [shelf: harness/models/glm-5.3] [shelf: harness/models/glm-5.3-flash] [shelf: harness/providers/kimi-api-platform]

### Failover

When a rolling window runs out the router moves work to the next provider that clears the floor. Pay as you go counts, and it spends real money, so the Budget Card says so before it happens. [shelf: kev/working-rules/no-research-subagents] is the reason. Agents died on provider limits mid-run.

## Ledger

`ledger.jsonl`. One line per finished unit. Model, effort, kind, charge, persona weight, passed first try. Ji-woo's report shows pass rate and cost per model per kind.

## Gates

- **Lead acceptance.** The staff lead for a unit reviews a contractor's diff in a fresh context before the unit moves.
- **Peter.** Polished features go to him in a fresh context, where he tries to break them. Findings reopen the unit.
- **Vex.** Anything touching keys, money, auth, or chain goes to her.
- **Beat Peter.** A lead's record shows how many times Peter caught them. Leads check their own work first.
