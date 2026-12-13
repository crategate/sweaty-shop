---
name: memory
description: Native memory modules, generated schemas, extraction rules, closeout flow, and verification. Use when changing memory files, compaction, journaling, zcode import, or ratchet reports.
verified: 2026-12-12
---

# Memory Implementation

`crates/sweatshop-core/src/memory/` owns deterministic filesystem memory. The CLI and TUI call the same core functions.

## Modules

| Module | Responsibility |
| --- | --- |
| `memory/mod.rs` | Digest extraction, candidates, resume capsules, current state, search, debrief, atomic writes, and verification |
| `memory/journal.rs` | Monthly capped journals and generated maps |
| `memory/context.rs` | Named unit context and accepted-unit result manifests |
| `memory/zcode.rs` | Explicit selected-rollout import and source provenance |
| `memory/ratchet.rs` | Evidence metrics and proposals after three repeated observations |

`agent.rs` owns direct-history compaction and recorder draining. `swarm.rs` materializes unit context and writes accepted results. `main.rs` exposes the `memory` command group and headless closeout. TUI shutdown and shift switching use the same roll path.

## Generated schemas

All schema-bearing generated JSON uses `version: 1`. Serde defaults preserve old event, outcome, and digest records when fields are added.

- `Digest` records source event ranges, objective, corrections, decisions, completed and pending evidence, shell checks and output, changed files, charges, questions and resolutions, next actions, and corrupt-line count.
- `MemoryCandidate` carries kind, statement, source shift, event range, creation date, verification state, and an optional supersession target.
- `Debrief` carries deterministic or model-draft mode, candidates, ratchet proposals, and an optional raw model reply.
- `UnitResult` carries unit id, outcome, check results, changed files, artifacts, and handoff.

Candidates and debriefs are review queues. Only a human-reviewed edit creates accepted shelf knowledge or an approved procedure.

## Extraction

`build_digest` streams `events.jsonl` and reduces it without a model. It uses:

- Explicit `DECISION:`, `DONE:`, `TODO:`, `NEXT:`, and `NOTES:` lines.
- User messages beginning with `Correction:`, `Actually,`, `Instead,`, or `No,`.
- Exact saved shell arguments joined to their tool result and saved output.
- Latest Work Order state per unit. `accepted` and `merged` count as completed.
- Question and resolution events joined by question id.
- Accepted-unit manifests for harness check evidence.

Corrupt JSONL lines are counted and skipped. Lists cap at 100 entries and evidence text at 2,000 characters. Event logs and imported rollouts cap at 32 MiB. Generated credit and dollar totals normalize to nine decimal places so floating-point accumulation cannot make equivalent rebuilds drift; raw ledger math stays unchanged.

## Unit context and results

`Unit.context` names shelf pieces, skills, dependency result manifests, and reference files. Its default ceiling is 2,000 estimated tokens. Empty context preserves the minimal card path.

The materializer rejects unsafe paths, files over 256 KiB, dependencies absent from `depends_on`, missing files, and token overflow. Fresh work and review specs receive the same named context without sharing mutable history.

After all required gates accept a unit, `swarm.rs` writes `units/<unit>.json`. Downstream cards receive only manifests named in `context.dependencies`. Merged code remains available through the worktree.

## Resume and compaction

`resume_capsule` caps generated Markdown at 1,200 estimated tokens. `current.md` caps at 2,000. Direct history over 6,000 estimated tokens compacts to a freshly built capsule plus about 3,000 tokens of recent complete turns. The retention loop starts at a user message and preserves assistant/tool-result pairing.

Composer drafts, queued input, and live streaming state never enter this transformation.

## Closeout and consistency

`record_until` drains queued events on cancellation. Headless commands await the recorder before `memory::roll`. TUI closeout cancels and joins work before the same step.

`write_atomic` writes a sibling temporary file and renames it. Identical content is left untouched. Journal rolls rebuild all shifts with the same project cwd and month, remove stale generated month parts, and retain `notes.md`.

`memory::verify` rebuilds every shift digest, compares canonical JSON, checks resume caps, and scans shelf map links. Canonical comparison avoids false staleness when two floating-point values serialize identically. Map findings include the exact README path so unrelated shelf damage stays distinguishable from shift damage.
