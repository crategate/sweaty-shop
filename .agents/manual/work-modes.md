---
name: work-modes
description: The path from a brief to verified work, and what the first live runs settled. Use when a brief arrives, when writing or approving a plan, or when asking why a plan came back.
verified: 2026-12-12
---

# Work Modes

How a brief becomes verified work. The shape follows Kimi Code's Tower, goal, and plan modes, and Anthropic's long-running harness. [shelf: harness/modes/kimi-tower] [shelf: harness/modes/kimi-goal-and-plan] [shelf: harness/loops/anthropic-long-running-harness]

## The flow

1. **Intake.** The boss drops a brief, any size. Chuma records an intake. Goal, in scope, out of scope, done checks, open questions, assumptions.
2. **Clarity gate.** Passes when the intake has zero open questions. No cap on questions. Chuma batches them and puts his default beside each. Nothing is priced or assigned before this passes.
3. **Plan mode.** Chuma writes a Work Order. One outcome, one check, a file scope, dependencies, a size class, a persona weight, and named bounded context per unit. A Budget Card sits on top.
4. **Approval.** The boss approves, trims, or edits. Plan approval cannot be bypassed. Optional auto-approve under a credit ceiling.
5. **Swarm.** Independent units run in parallel. Each contractor gets a fresh context, its own worktree and branch, and never prompts.
6. **Gates.** Lead acceptance, then Peter for polished features, then Vex for anything sensitive. See `staff-and-routing.md`.
7. **Merge.** Units merge in dependency order after review. A verified unit gets a commit.
8. **Report.** A prompt to unit map, what changed, the evidence, and actual spend against the estimate. Accepted units also write result manifests for downstream cards.
9. **Closeout.** The recorder drains, then deterministic rolling writes the digest, resume capsule, current state, candidates, and journal. Model distillation needs separate approval.

## What the build settled

Checked live on a scratch repo, 2026-12-12, with GLM on every line.

- **Small asks stay small, by rule.** Chuma's intake ends in a small flag or in an intake with questions. `chuma::gate` reads it, and no model judges it twice. A trivial ask goes straight back to the draft. A complete one goes to the plan. A loose one opens the questions. Up to four rounds.
- **Questions are answered in a template.** Each carries an id and Chuma's default. `q1: yes` on a line is an answer. A blank line takes the default. A reply in free words goes back to Chuma.
- **The plan is validated before the boss sees it.** One outcome and one check a unit, a known lead, an acyclic graph, a ceiling above zero. A plan that fails goes back to Chuma once with the report.
- **Chuma writes units. The router prices them.** Each unit gets a work line and a line a gate, and the card is the sum.
- **A thinking model can think past its output.** An intake spent 8,192 tokens on reasoning and wrote nothing. The vendor called it a normal stop. The harness calls it what it is, and Chuma gets one more try on a short fuse.
- **A new message leaves the old reasoning out.** GLM answered an empty turn when an earlier tool loop came back with its reasoning. Only a loop in progress carries its own.

## Rules the boss's own corrections forced

- **Loose spec, ask. Complete spec, go.** The clarity gate applies to loose briefs. A fully choreographed brief skips the questions, because re-asking burns the quota the gate protects. [shelf: kev/working-rules/confirm-target-before-building]
- **Emphasis is a hard boundary.** A scope stated in caps is literal. No agent substitutes a cheaper or smarter variant without asking. A cheaper variant is a proposal. [shelf: kev/working-rules/clean-slate-when-kev-says-new-instance]
- **His hands on the controls.** When the boss is validating a flow, agents do read-only diagnosis and hand over exact commands. They never send a state-changing transaction for him. [shelf: kev/working-rules/dont-finish-kevs-tests-for-him]
- **Name the loop.** After repeated fix and hand back, Chuma says so and proposes a different approach instead of turning again. [shelf: kev/working-rules/dont-finish-kevs-tests-for-him]
- **One-line risk.** A plan names its failure modes in a line each. Concessions raise credibility with this boss. [shelf: kev/working-rules/kev-idea-stress-testing]
- **Small asks stay small.** A trivial ask does not get a plan. It runs as one unit with no gate. [shelf: kev/working-rules/kev-right-sized-effort]

## Reports

A finished Work Order ships with a prompt to unit map. The boss tests at once and reads anything he cannot find as cut work. [shelf: kev/working-rules/confirm-target-before-building]

A contractor ends its unit with one `NOTES:` line when a step could have been a script or the card left it guessing. A clean unit ends without one. The journal collects those lines for the ratchet.

## Questions on the way

Work raises questions the brief never answered. An agent does not wait on one and does not guess in silence.

1. It calls `question` with the question and the default it will use.
2. It goes on with that default and says so in its reply.
3. Its row on the Shop Floor reads `asking` in violet, with a double knock. The thread carries the question and the default.
4. The boss opens unresolved questions with `<Space>Q`. `a` accepts the selected default; `r` opens a reply composer. The event stream never opens the view or changes INSERT state.
5. A `QuestionResolved` event preserves the answer, source, and time. The current run keeps its default; later direct history receives the resolution for subsequent work.
6. Unresolved indicators survive worker completion. The digest and journal carry both questions and resolution counts. A question the card could have answered is a fault in the card, and Chuma reads the count.

Nothing waits on an answer, so a question never enters the sign-off tray. A sign-off does. Built and fuzz tested on 2026-12-12; a true pty check of the violet state remains outstanding.
