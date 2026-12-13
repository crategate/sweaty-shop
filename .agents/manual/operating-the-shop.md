---
name: operating-the-shop
description: Keys and settings, the headless commands, and what a report carries. Use when a key is missing, when running plan or order from a script, or when writing a report.
verified: 2026-12-12
---

# Operating the Shop

What the boss touches outside a plan. Keys, settings, headless work, and memory commands.

## Keys and settings

`<Space>,` or `:settings`. Keys on top, each with its environment name and where it stands. The Shop tunables under them, and the row under the cursor explains itself in full.

- `Enter` on a key row opens a hidden editor. What is typed lives in the editor's own buffer. It is never echoed, never drawn as dots per key, never in the draft, the log, or a shift file. Eight stars and nothing else.
- `Enter` writes the line to `~/.config/llm/api-keys.env`, replacing the old value or adding it. The file is written whole and renamed, mode 0600. An empty entry clears the key.
- `SWEATSHOP_SECRETS_FILE` points the Shop at another key file. It is for a test or a second machine.
- A Shop row takes a new value the same way. It lands in `~/.config/sweatshop/shop.toml` with the comments around it kept, and it takes effect at once.

## Headless

- `sweatshop run "<prompt>"` answers one prompt and rolls its shift at completion. `--model`, `--effort`, `--agent`, `--persona`, and `--max-turns` override the run defaults.
- `sweatshop plan "<brief>" --yes` reads the brief, takes defaults for Chuma's questions, validates, prices, and saves `order.json` in its shift. Without `--yes`, questions wait on terminal answers.
- `sweatshop order <order.json>` runs an approved order, brings each verified unit back, prints the report, and exits nonzero when a unit did not finish.
- `sweatshop shifts` lists shifts newest first. `sweatshop --shift <id>` reopens one in the TUI.
- `sweatshop models list` shows configured models. `sweatshop models ping` makes live calls and requires configured provider keys.

Headless closeout drains recorded events before rolling memory. Failed work remains available for resume and diagnosis.

## Memory

```sh
sweatshop memory roll --shift <id> [--book <book>]
sweatshop memory resume [--shift <id>]
sweatshop memory debrief --shift <id> [--book <book>]
sweatshop memory search "<terms>" [--project P] [--date YYYY-MM] [--kind K] [--shift ID] [--limit N]
sweatshop memory import-zcode --rollout <path.jsonl>
sweatshop memory ratchet
sweatshop memory verify
```

Roll, resume, search, import, ratchet, verification, and default debrief make no generation-model call. Debrief adds a model draft only with `--approve-model-call`; `--max-credits` defaults to 5 and dollar spend is refused. Model candidates remain unreviewed.

See `memory.md` for artifact selection and `../build/memory.md` for schemas and closeout internals.
