---
name: bookshelf
description: How the bookshelf is laid out and read, the tools that reach it, and how the Shop remembers. Use when adding a book or a piece, when nothing matched, or when closing a shift.
verified: 2026-12-12
---

# Bookshelf

The library the agents read from. It lives outside this repo at `~/dev/bookshelf`, its own private git repo, so other tools can read it too. The boss's structure, 2026-12-11.

## Rules

1. Every book is a folder. A book can be a project, a skill, a person, anything.
2. The map is `README.md` at the top level of every book folder and every chapter folder. One line per item, written as a trigger for when to open it.
3. Pieces are small. One idea each.
4. Duplication across books is fine.
5. `audience: private` on a book or chapter means it never loads on its own.

```
CATALOG.md            the shelf
<book>/README.md      the book's map
<book>/<chapter>/     a chapter folder with its own README.md map
    <piece>.md        one idea
skills/<name>/SKILL.md
```

## Reading path

Three steps, capped in tokens at each level. Only matched pieces ever load.

```
CATALOG.md  ->  book README.md  ->  chapter README.md  ->  piece
```

Agents zoom into any book cheaply and pick only the relevant pieces from its contents map. Loading a whole book is almost never right. [shelf: kev/working-rules/token-efficient-agent-context]

## Tools for agents

| Tool | Returns |
| --- | --- |
| `shelf_catalog` | The catalog. Cheap enough to inline |
| `shelf_open` | One contents page, by folder path |
| `shelf_search` | Matching pieces with their one-liners, ranked |
| `shelf_read` | One piece |

## Automatic use

Each prompt runs a search. The top three pieces inject under "From the Bookshelf, may be stale". A worker can search again mid unit.

## Search

Lexical. Term matches weighted title, then one-liner, then body. Deterministic, no embeddings. A local embedding model can re-rank later without changing the path.

## Private

Personal books never auto-inject. Jobhunt, malware evidence, research dossiers, positions, the boss's profile.

## Publish

The Shop's own docs have one source, the repo. `_tools/publish_shop.py` on the shelf copies them across and writes the maps of the two chapters it owns.

- `.agents/manual/` becomes `sweaty-shop/manual/`. How the Shop works, for anyone working under it.
- `.agents/build/` becomes `sweaty-shop/build/`. How the Shop is built, for anyone changing it.
- `staff/` and `memory/` stay on the shelf as independent data. Edit them there directly.

Edit in the repo, then run the script with no arguments. Run it with `--check` to list what drifted. When the repo and the shelf disagree, the repo is right.

## Import

`_tools/import_zcode_memories.py` in the shelf copies the zcode memory stores in and writes the maps. It leaves hand-written maps alone.

## Memory

The shelf is also the memory. It keeps five kinds, and each has one home.

| Kind | Answers | Lives in | Loads |
| --- | --- | --- | --- |
| Working | What is in front of me | The shift or the session | Always |
| Raw | What exactly happened | `~/.local/share/sweatshop/`, append only | Never whole. Indexed |
| Journal | What happened, when, and what it cost | `<book>/journal/`, one box a month | On demand |
| Pieces | What is true, what was decided, what bites | `<book>/<chapter>/` | Top three on a match |
| Procedures | How it is done here | Rules, scripts, skills, templates | By rule or by trigger |

The native path is `sweatshop memory roll --shift <id>`. It rebuilds the shift digest, resume capsule, candidates, current project state, and monthly journal with no model call. Headless completion and clean TUI closeout run it after draining events.

`sweatshop memory resume` prints a bounded continuation brief. `memory search` applies lexical project, date, kind, and shift filters. `memory debrief` writes review candidates and measured ratchet proposals. `memory import-zcode` ingests one explicitly selected rollout. `memory verify` checks generated state and shelf map links.

The shelf's `memory/` book maps the full operating contract. `memory/data/` covers files and provenance, `operations/` closeout and import, `retrieval/` search and compaction, `promotion/` debrief and the ratchet, and `assurance/` verification and privacy. Read only the matching piece.
