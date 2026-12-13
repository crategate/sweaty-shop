---
name: architecture
description: Crates, core modules, event flow, threading, and threads. Use when adding a module, a tool, an event, or an agent kind.
verified: 2026-12-12
---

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
| `planning` | Intake, the clarity gate, the plan writer, pricing, the proposal, the goal |
| `memory` | Digests, resume capsules, current state, journals, named unit context, result manifests, zcode import, search, and ratchet reports |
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
- **Unit run.** A contractor on one unit. Fresh context, the unit card, and only its named shelf pieces, skills, files, and dependency result manifests. Nothing conversational carries over. [shelf: harness/loops/anthropic-long-running-harness]

Every assistant message that carries tool calls must be followed by a tool result for each call. On resume, a thread ending in unanswered calls gets a synthetic result, "interrupted".

Direct history over 6,000 estimated tokens compacts into a fresh 1,200-token resume digest plus about 3,000 tokens of recent complete turns. Compaction preserves tool-result pairing and never touches composer or live-only state.

Headless completion and TUI closeout cancel work, join tracked tasks, drain the recorder, and call `memory::roll`. Raw events remain canonical. Digests, journals, current state, and candidates are deterministic rebuilds; model debrief is a separate explicitly approved command.
