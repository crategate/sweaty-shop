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

## Import

`_tools/import_zcode_memories.py` in the shelf copies the zcode memory stores in and writes the maps. It leaves hand-written maps alone. A deep second pass runs inside the Shop once the Shop exists.
