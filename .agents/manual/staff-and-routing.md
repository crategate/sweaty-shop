---
name: staff-and-routing
description: The roster, the profile folder, persona weight, and the gates each member runs. Use when picking a lead, writing a profile, or asking who reviews what.
verified: 2026-12-12
---

# Staff and Routing

No profile owns a model or an effort level. The router picks per unit, from data. The boss was firm on this.

## Staff

| Id | Name | Role | One line |
| --- | --- | --- | --- |
| `chuma` | Chuma | Shop Foreman | Orchestrates the floor. Turns a brief into priced work plans, runs loops and swarms, and kills anything that stops paying for itself |
| `michael` | Michael | Design Systems Lead | Owns the design system. Every screen is a component that scales |
| `zelda` | Zelda | Designer | View by view. Ships bold and fast |
| `dot` | Dot | Designer | View by view. 8px grid perfectionist |
| `jiwoo` | Ji-woo | Data Scientist | Keeps the ledger that decides which model gets which job |
| `grace` | Grace | Developer | Boring reliable code, always has a rollback plan |
| `frankie` | Frankie | Developer | Fastest hands in the Shop |
| `iris` | Iris | Developer | Loudest voice in code review |
| `peter` | Peter | QA Lead | Total prick, great at his job. Every polished feature lands on his desk |
| `vex` | Vex | Security Lead | Elite hacker. Finds the cheap vulnerability in a rushed deliverable |

Shop lore. The dev team is three women hired on Ji-woo's data. The first man developer hire is still an open req. Chuma carried a rifle before he ran a floor, and the floor can tell.

Contractors are nameless, numbered `C-001` up, and do most of the work. [shelf: sweaty-shop/decisions/sweaty-shop-design-principles]

## Profile file

Named staff are optional bookshelf data. `[staff] books = ["staff"]` loads roster books relative to the shelf. `[]` or a missing book means contractors only. One folder per member, `<roster-book>/<id>/`, holds `profile.toml` and an on-demand guide. Firing deletes the folder or sets `fired = true`.

The shipped roster lives at `~/dev/bookshelf/staff/`, independently of the Shop repo. Custom installations name their own books. Duplicate ids, unsafe paths, malformed profiles, and duplicate `foreman`, `qa`, or `security` roles are load errors.

```toml
id = "chuma"
name = "Chuma"
role = "foreman"
title = "Shop Foreman"
equity = "1.5%, 90% unvested, clawback on termination"
tagline = "Hold the line. Count the credits."
covers = []                  # roles this profile can pivot into
capabilities = ["read", "search", "bookshelf", "jev", "workorder"]
guide = "staff/chuma"   # where the guide sits on the shelf. It never loads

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

Capabilities. `read`, `write`, `shell`, `web`, `search`, `bookshelf`, `jev`, `workorder`, `dispatch`. A tool outside the capability set does not exist for that profile. The `question` tool is the one exception. Every agent has it, because it is a power over nothing.

## Guides

Each profile names its guide, a chapter on the shelf under `staff/<id>`. The role card carries one line that says where. The guide itself never loads, because context is a budget. A member of staff opens it before work that is new to them.

Edit profiles and guides directly in the bookshelf. `staff/README.md` is the floor protocol, who hands what to whom. `_tools/publish_shop.py` never copies or deletes this independent data.

Collaboration uses deterministic packets rather than shared conversations. Chuma names bounded unit context. Accepted units publish result manifests. Reviews receive those named materials and the diff. Worker questions persist until boss resolution. Shift digests carry the final evidence, and each staff guide names only that role's memory and ratchet duties.

## Persona weight

0.0 to 1.0 per unit. Which layers load follows `context-rules.md`. The ledger records the weight so Ji-woo can correlate it with outcomes.

## Gates

- **Lead acceptance.** The staff lead for a unit reviews a contractor's diff in a fresh context before the unit moves.
- **QA role.** Polished features go to the active `qa` profile in a fresh context. Peter holds that role in the shipped roster. Findings reopen the unit.
- **Security role.** Anything touching keys, money, auth, or chain goes to the active `security` profile. Vex holds that role in the shipped roster.
- **Beat QA.** A lead's record shows how many times QA caught them. Leads check their own work first.
