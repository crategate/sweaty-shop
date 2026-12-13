---
name: data-and-build-state
description: What lives on disk, and what is built and what is not. Use when adding a path or a ledger, or before assuming a feature exists.
verified: 2026-12-12
---

# Data and the State of the Build

Where every byte the Shop writes goes, and what exists today. [shelf: kev/working-rules/parallel-sessions-shared-repo]

## Data on disk

| Path | Holds |
| --- | --- |
| `~/.config/sweatshop/` | Overrides. `shop.toml`, `keymap.toml`, `themes/` |
| `~/.local/share/sweatshop/shifts/<id>/` | Canonical `events.jsonl`, `meta.json`, `draft.txt`, `checkpoints/`, `tools/`, `order.json` from a headless plan |
| `~/.local/share/sweatshop/shifts/<id>/digest.json` | Rebuilt objective, decisions, corrections, work state, checks, files, spend, questions, and source event ranges |
| `~/.local/share/sweatshop/shifts/<id>/resume.md` | Continuation capsule capped at 1,200 estimated tokens |
| `~/.local/share/sweatshop/shifts/<id>/memory-candidates.json` | Generated decision and correction candidates, separate from accepted shelf knowledge |
| `~/.local/share/sweatshop/shifts/<id>/debrief.json` | Deterministic closeout, ratchet proposals, and optional approved model draft |
| `~/.local/share/sweatshop/shifts/<id>/units/` | Accepted-unit result manifests with checks, files, artifacts, and handoffs |
| `~/.local/share/sweatshop/shifts/<id>/zcode-import.json` | Source name, hash, turn count, and corrupt-line count for an explicit rollout import |
| `<project>/.sweatshop/worktrees/` | One worktree a unit. Excluded from a status. Gone once the unit merges |
| `~/.local/share/sweatshop/usage.jsonl` | One line per model call, for the rolling credit windows |
| `~/.local/share/sweatshop/ledger.jsonl` | One line per finished unit, for the router |
| `~/.cache/sweatshop/web/` | Fetch cache |
| `~/.local/state/sweatshop/log/` | Trace log. stdout belongs to the TUI |
| `~/dev/bookshelf/` | Not the Shop's to own. The library agents read, and where project memory lands. See `../manual/bookshelf.md` |
| `~/dev/bookshelf/<book>/current.md` | Latest generated project focus, verified checks, failures, questions, and next actions |
| `~/dev/bookshelf/<book>/journal/` | Generated monthly engineering logs, maps, and hand-written cross-harness notes |
| `~/dev/bookshelf/staff/` | Optional named roster, profiles, and modular role guides |
| `~/dev/bookshelf/memory/` | Independent operating contract for native and cross-harness memory |

## State of the build

Updated as work lands. Check here before assuming something exists.

- [x] Core: config, catalog, shift store, bus
- [x] Core: OpenAI Chat Completions streaming, `models ping`. Z.ai live on three models, Jev live, Kimi wired to the pay as you go platform
- [x] Core: tools, policy, checkpoints, agent loop, headless `run`, `undo`. Guards proven live on 2026-12-11
- [x] Core: web fetch and search, bookshelf loader and tools, Jev client and tool. Proven live on 2026-12-11
- [x] TUI: keymap, themes, composer, Desk, Shop Floor, tray, hints, cheatsheet. Proven live in a pty on 2026-12-12
- [x] TUI: Micromanage, Catwalk, change flash, syntax highlighting. A real run and a real gate watched through them
- [x] Stage 2: Chuma's intake, clarity gate, plan writer, Budget Card, order, clarity, and settings popups. Proven live on 2026-12-12
- [x] Stage 2: swarm, worktrees, gates, ceilings, window parking, merge. Live on a scratch repo on 2026-12-12. The last run of the day merged all six units of a five function job in 7 minutes for 47 credits against an estimate of 61, every unit on its first attempt
- [x] Chuma's short fuse retry for a model that thinks past its output. Built and unit tested around its neighbors, not yet seen live, because the next plan passed without it
- [x] Stage 2: goal mode, router with priors and ledger, persona weight, DeepSeek on its own key
- [x] Core: estimates calibrated from three live orders, the policy tokenizer fixed on real commands, a still TUI writes nothing
- [ ] Headless `plan` and `order` are proven live. The goal loop is proven under a scripted worker only
- [x] Named staff load from optional bookshelf roster books. Chuma ships with `role = "foreman"` in `bookshelf/staff/chuma/`; an empty roster supports contractors only
- [x] The `question` tool, persistent resolutions, boss-only `<Space>Q`, and violet asking state. Model and keyboard fuzz tests cover the lifecycle; a true pty color check remains outstanding
- [x] A contractor ends a unit with one `NOTES:` line when a step could have been a script. Ratchet reports count repeated lines
- [x] Native deterministic memory. Shift digests, resume capsules, current state, rolling journals, candidates, zcode rollout import, filtered search, verification, and closeout flushing
- [x] Named bounded unit context, accepted-unit result manifests, direct-history compaction, Jev evidence records, and three-observation ratchet proposals
- [x] The manual and build docs publish to the bookshelf. Staff guides and the expanded memory book are independent shelf data
- [ ] Next. Model-backed debrief needs an explicitly approved live run. Local model leg, MCP client and Brave control, shift fork, and richer retrieval evaluation remain open
