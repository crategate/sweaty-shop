---
name: writing-rules
description: The boss's writing rules and the check before handing over prose. Use when writing anything the boss reads.
verified: 2026-12-12
---

# Writing Rules

Anything written for the boss. Docs, commit messages, reports, plans, anything he reads.

## Hard rules

- No em-dashes.
- No stock LLM phrasing. No triads, no adjective stacks, no "end-to-end", no "production-grade".
- No repetition. One verb does not appear twice in a scan column or a set of parallel bullets. The boss counted "built" eight times in his resume's scan column.
- No puns.
- Do not overwrite. One idea gets the words it needs and no more.

Sources. [shelf: writing/rules/kev-writing-style-no-emdash] [shelf: writing/anti-patterns/repetition-and-stock-phrasing]

## Before handing over prose

1. Count repeated words. Replace the repeats.
2. Read the scan column alone, the first word or two of each bullet. It must not repeat.
3. Cut every adjective that a number could replace.
4. Read one sample from the same form in [shelf: writing/voice-samples] and compare the cadence.

The samples only count for the form being written. A cover letter sample does not license a form answer's voice.

## In this repo

- Docs are plain and direct. Short sentences. A reader who knows the domain should never have to reread a line.
- Keys and names are literal. See `principles.md`.
- Code comments say why, never what the next line obviously does.
- Match the surrounding file's comment density.

## Known weak spot

Form answers and outbound prose are where agents fail hardest for this boss. Tens of thousands of words of samples exist and the answers were still bad. For anything outbound, load [shelf: writing/anti-patterns] and one same-form sample before the first draft, and state facts with numbers instead of qualities.

## Tooling

A repetition count is deterministic. A small check that lists repeated words per document belongs in the Shop, not in a model call.
