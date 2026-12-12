# Architecture

Headless core, thin client. One tokio task per agent. Everything is an event on an append-only log. [shelf: harness/architecture/headless-core-thin-client]

## Crates

| Crate | Holds | Must not hold |
| --- | --- | --- |
| `sweatshop-core` | Config, providers, tools, policy, agent loop, shift store, staff, bookshelf, Jev, web, budget, router, Work Orders, orchestration | Any TUI type |
| `sweatshop-tui` | Keymap, themes, view state reducer, rendering, composer | Any agent logic, any network call |
| `sweatshop` | CLI parsing, wiring, logging | Logic |

## Core modules

| Module | Job |
| --- | --- |
| `event` | `Event`, `AgentId`, `Usage`, `Bus`. The only output of the core |
| `config` | `shop.toml`, XDG paths, embedded defaults |
| `secrets` | Reads `~/.config/llm/api-keys.env`. A key type that redacts its Debug |
| `catalog` | `models.toml`. Providers, models, credit multipliers, plan quotas |
| `shift` | Append-only `events.jsonl` per shift, replay, drafts, checkpoints |
| `provider` | `Provider` trait, OpenAI Chat Completions streaming, SSE parsing |
| `tools` | `Tool` trait, registry, one file per tool |
| `policy` | Command classification, the three gates, sign-offs |
| `agent` | The loop. Stream, persist, run tools, repeat, honor the cancel token |
| `staff` | Profiles, the persona weight |
| `bookshelf` | Catalog, contents pages, pieces, lexical search |
| `jev` | Native client, scrubber, cache |
| `web` | Fetch with cache, search backends |
| `budget` | Credit estimates, Budget Card, usage ledger |
| `router` | Priors, ledger, the pick function |
| `workorder` | Work Order and Goal types, validation, the contractor card |
| `kim` | Intake, the clarity gate, the plan writer, pricing, the proposal, the goal |
| `swarm` | Worktrees, the runs, the gates, the merge, windows and ceilings. `Labor` is the seam, and a scripted worker stands in under test |

## Event flow

```
agent task ──publish──▶ Bus ──▶ TUI reducer ──▶ frame
                │
                └──persist (non live-only events)──▶ shifts/<id>/events.jsonl
```

- Deltas (`ReasoningDelta`, `TextDelta`, `ToolArgsDelta`, `Heartbeat`) are live only. The `Assistant` event that follows is authoritative and persisted.
- A client that lags replays the log. The reducer must accept an `Assistant` event with or without deltas before it.
- Snapshots (`WorkOrder`, `Intake`, `Goal`) are latest-wins. Each one is persisted whole, so replay ends on the current state.

## Threading

- One `CancellationToken` per agent run. `Esc`-free stopping goes through the token, never through a kill.
- Agents never prompt a human directly. A tool that needs the boss queues a `SignOff` event and waits on a oneshot. Workers in a swarm do not wait, they get a tool error and report back. [shelf: harness/modes/kimi-tower]
- File writes and checkpoints go through the shift store under one mutex. Ordering in the log is the ordering of what happened.

## Threads

A thread is one agent's message history. Two kinds.

- **Direct line.** The boss talks to a staff member or a contractor. History persists across the shift.
- **Unit run.** A contractor on one unit. Fresh context, only the unit card and its files. Nothing carries over. [shelf: harness/loops/anthropic-long-running-harness]

Every assistant message that carries tool calls must be followed by a tool result for each call. On resume, a thread ending in unanswered calls gets a synthetic result, "interrupted".

## Data on disk

| Path | Holds |
| --- | --- |
| `~/.config/sweatshop/` | Overrides. `shop.toml`, `keymap.toml`, `themes/`, `staff/` |
| `~/.local/share/sweatshop/shifts/<id>/` | `events.jsonl`, `draft.txt`, `checkpoints/`, `tools/`, `order.json` from a headless plan |
| `<project>/.sweatshop/worktrees/` | One worktree a unit. Excluded from a status. Gone once the unit merges |
| `~/.local/share/sweatshop/usage.jsonl` | One line per model call, for the rolling credit windows |
| `~/.local/share/sweatshop/ledger.jsonl` | One line per finished unit, for the router |
| `~/.cache/sweatshop/web/` | Fetch cache |
| `~/.local/state/sweatshop/log/` | Trace log. stdout belongs to the TUI |

## State of the build

Updated as work lands. Check here before assuming something exists.

- [x] Core: config, catalog, shift store, bus
- [x] Core: OpenAI Chat Completions streaming, `models ping`. Z.ai live on three models, Jev live, Kimi wired to the pay as you go platform
- [x] Core: tools, policy, checkpoints, agent loop, headless `run`, `undo`. Guards proven live on 2026-12-11
- [x] Core: web fetch and search, bookshelf loader and tools, Jev client and tool. Proven live on 2026-12-11
- [x] TUI: keymap, themes, composer, Desk, Shop Floor, tray, hints, cheatsheet. Proven live in a pty on 2026-12-12
- [x] TUI: Micromanage, Catwalk, change flash, syntax highlighting. A real run and a real gate watched through them
- [x] Stage 2: Kim's intake, clarity gate, plan writer, Budget Card, order, clarity, and settings popups. Proven live on 2026-12-12
- [x] Stage 2: swarm, worktrees, gates, ceilings, window parking, merge. Live on a scratch repo on 2026-12-12. The last run of the day merged all six units of a five function job in 7 minutes for 47 credits against an estimate of 61, every unit on its first attempt
- [x] Kim's short fuse retry for a model that thinks past its output. Built and unit tested around its neighbors, not yet seen live, because the next plan passed without it
- [x] Stage 2: goal mode, router with priors and ledger, persona weight, DeepSeek on its own key
- [x] Core: estimates calibrated from three live orders, the policy tokenizer fixed on real commands, a still TUI writes nothing
- [ ] Headless `plan` and `order` are proven live. The goal loop is proven under a scripted worker only
- [ ] Next. Local model leg, MCP client and Brave control, shift list and fork, step digest
