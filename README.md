# Sweaty Shop

A local first, keyboard only, vim mode agent harness in Rust. You are the boss of a shop. Staff profiles and nameless contractors do the work. Chuma, the foreman, turns a brief into a plan, prices it, and runs it.

- Headless core, thin ratatui client
- Three views. Desk, Catwalk, Micromanage
- Plan mode with a Budget Card, goal mode with stop rules, parallel work in git worktrees
- Routing per unit from a results ledger. No profile owns a model
- Reads the [bookshelf](../bookshelf), a library of books with contents pages, so only the relevant pieces load. Its manual publishes there, and every shift is journaled into it
- Deterministic shift digests, rolling journals, current project state, bounded resume capsules, filtered memory search, and explicit zcode rollout import
- Named unit context and result manifests for collaboration without sharing whole agent conversations
- Optional named staff live in `../bookshelf/staff/<id>/`, with a profile and a guide. An empty roster runs contractors only

## Run

```
cargo run -- models ping     # one live call per model and Jev
cargo run -- run "prompt"    # headless
cargo run                    # the TUI
cargo run -- keys            # the hotkey cheatsheet
```

## Configure

Defaults ship in `config/`. Overrides go in `~/.config/sweatshop/`. `[staff] books` names roster books relative to the bookshelf; `[]` runs contractors only. Keys go in `~/.config/llm/api-keys.env` and nowhere else.

Agents working in this repo start at `AGENTS.md`.

## License

Copyright (c) shifkey <170539925+crategate@users.noreply.github.com>

MIT. See [LICENSE](./LICENSE).
