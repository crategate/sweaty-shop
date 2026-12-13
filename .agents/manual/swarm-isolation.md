---
name: swarm-isolation
description: Worktrees, the gates a unit passes, merge, windows, and ceilings. Use when running a swarm, reviewing a unit, or asking why a unit waited or stopped.
verified: 2026-12-12
---

# Swarm and Isolation

One approved Work Order, run to its checks. Every rule here was forced by a live run that refused ordinary work. [shelf: kev/working-rules/parallel-sessions-shared-repo]

## Isolation

One git worktree and branch per unit under `.sweatshop/worktrees/<unit>`, on `sweatshop/<unit>`. `.sweatshop/` goes into `.git/info/exclude`, so it never shows in a status. [shelf: kev/working-rules/parallel-sessions-shared-repo] is the reason. Files changed under an agent's feet in another repo.

- **A unit is cut from the tree as it stands when it starts.** HEAD, or a snapshot commit when the boss has uncommitted work. Never from one commit fixed at the start of the order. Live, a unit could not find work that had already merged, and its contractor spent nine turns walking the history for it.
- **A unit starts only once what it depends on is merged.** Accepted is not enough. Live, in the mode where the boss merges, two dependents started the moment their dependency was accepted, before the merge landed, and were cut from a tree without it.
- **A contractor carries the lean tools.** Read, list, search, edit, write, bash, question, and Jev. No general bookshelf or web tools. Its card says the tree already holds what it depends on and to stay in it.
- **Context is named and bounded.** `unit.context` selects shelf pieces, skills, reference files, and dependency result manifests, capped at 2,000 tokens by default. Missing files, unsafe paths, and overflow stop the run before dispatch. Reviews compile the same named context fresh beside the diff.
- **Accepted units write result manifests.** `units/<unit>.json` records outcome, check evidence, changed files, artifacts, and handoff. A dependent receives only the manifests its card names; merged code comes through its worktree.
- **Nobody answers a contractor mid-run.** A tool that would ask is refused, and the refusal says so. The boss can resolve a persisted worker question for later work.
- **A question goes up and the work goes on.** A contractor that cannot answer something from its card calls `question` with the default it will use, then uses it. Its row turns violet and reads `asking`. Nothing waits.
- **The harness runs the check.** Its exit code is the only thing that says a unit is done. The contractor runs it too, before it says it is done.
- **A unit that changes nothing still passes its gate.** Nothing is committed for it, and its merge changes nothing. The first version passed `-A` to git after `--`, so a unit that only verified the work could not be recorded.
- **Gates.** The lead reads the diff and ends on `VERDICT: accept` or `VERDICT: reopen`. The last such line wins. No verdict line counts as a reopen. A reopened unit goes again with the finding on its card, every gate included. Two attempts, then the unit is named as failed and what waited on it is skipped.
- **Merge.** The boss's latest tree goes under the unit first, so a conflict lands in the contractor's worktree. A clean tree gets `git merge --no-ff` and the worktree goes. A dirty tree gets the change applied and nothing committed. `merge = "ask"` waits for the boss's `m`, and `auto` brings each unit back on its own. A unit already back stays back when asked again. In ask mode the next wave waits for that merge, so what depends on a unit is always in the tree it is cut from.
- **Windows.** A unit whose model has no window left parks until the window frees. Under headroom it moves to another provider, never one that spends money the boss did not see on the card.
- **Ceilings.** The order stops at the credits, dollars, turns, or minutes on the card. A contractor stops at 150 percent of its unit estimate, and the rest of the order keeps its budget. The estimate has to be true for that to be fair. See `budget.md`.
