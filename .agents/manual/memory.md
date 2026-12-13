---
name: memory
description: Shift digests, rolling journals, resume capsules, zcode import, retrieval, and closeout. Use when continuing old work, importing a session, searching history, or closing a shift.
verified: 2026-12-12
---

# Memory

The Shop remembers work in layers. Raw events are the evidence. Generated files make that evidence small enough to use. Accepted shelf pieces hold only lessons that should change later work.

The operating contract and cross-harness rules live in the shelf's `memory/` book. This piece covers the Shop commands and daily workflow.

## What lives where

| Layer | Home | Purpose |
| --- | --- | --- |
| Raw evidence | `shifts/<id>/events.jsonl`, saved tool output, `usage.jsonl`, `ledger.jsonl` | Exact history and provenance |
| Shift digest | `shifts/<id>/digest.json` | Objective, corrections, decisions, work state, checks, files, spend, questions, and next actions |
| Resume capsule | `shifts/<id>/resume.md` | A continuation brief capped at 1,200 tokens |
| Unit results | `shifts/<id>/units/<unit>.json` | Accepted outcome, check evidence, changed files, artifacts, and handoff |
| Current state | `<book>/current.md` | Latest focus, verified checks, failures, unresolved questions, and next actions |
| Journal | `<book>/journal/<month>.md` | Monthly engineering log, split into capped parts when needed |
| Candidates | `memory-candidates.json` and `debrief.json` | Proposed facts, never accepted knowledge by default |
| Knowledge and procedures | Mapped shelf pieces, scripts, rules, skills, and templates | Reusable lessons and deterministic replacements |

Generated files rebuild from raw events. No prompt loads a raw log or journal in full.

## Closeout

Headless `run`, `plan`, and `order` roll memory after their recorders drain. TUI quit and shift switch cancel work, await tracked tasks, drain events, and roll the shift. This path makes no model call.

Roll a shift again after importing or repairing evidence:

```sh
sweatshop memory roll --shift <id>
sweatshop memory roll --shift <id> --book <book>
```

A second roll with unchanged inputs writes identical content. Without `--book`, the project folder name selects an existing shelf book. Other projects fall back to `sweaty-shop`.

## Resume and search

```sh
sweatshop memory resume
sweatshop memory resume --shift <id>
sweatshop memory search "router cache" --project sweaty-shop --kind decision
sweatshop memory search "failed" --date 2026-12 --shift <id> --limit 10
```

Search kinds are `objective`, `correction`, `decision`, `completed`, `pending`, `check`, `question`, and `next`. Terms use deterministic lexical matching. Results point to the source digest and shift.

Direct-thread history compacts above 6,000 estimated tokens. The harness builds a fresh 1,200-token resume digest and retains about 3,000 tokens of recent complete turns. Independent units receive their named context instead of a direct thread's capsule.

## Debrief and the ratchet

```sh
sweatshop memory debrief --shift <id>
sweatshop memory ratchet
sweatshop memory verify
```

The default debrief is deterministic. It rolls the shift, writes candidates from explicit decisions and corrections, and embeds measured ratchet proposals. Candidates require review before they become mapped shelf knowledge.

A model draft requires separate explicit approval:

```sh
sweatshop memory debrief --shift <id> --approve-model-call --max-credits 5
```

That path estimates and prints the price, refuses dollar spend, and marks model candidates `model_unreviewed`. It does not promote routing, procedures, or facts.

The ratchet report counts first-attempt passes, judged checks, questions, resolutions, Jev cache use, and credits. Three matching observations create a `proposed` rule, script, template, workflow, or context-contract candidate. Nothing promotes itself.

## Import zcode

```sh
sweatshop memory import-zcode --rollout /path/to/selected-rollout.jsonl
```

Import reads only the named JSONL file. It scrubs user and assistant text, records the source file name and hash, creates a normal shift, and rolls its memory. It never scans a hidden session database.

The older `_tools/import_zcode_memories.py` shelf importer remains available for its separate memory-store format.

## Read only what the task needs

Start with `current.md` for present state, `resume.md` for continuation, or filtered `memory search` for a specific fact. Open `digest.json` for evidence. Read raw event ranges only when the digest cannot answer the question.
