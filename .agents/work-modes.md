# Work Modes

How a brief becomes verified work. The shape follows Kimi Code's Tower, goal, and plan modes, and Anthropic's long-running harness. [shelf: harness/modes/kimi-tower] [shelf: harness/modes/kimi-goal-and-plan] [shelf: harness/loops/anthropic-long-running-harness]

## The flow

1. **Intake.** The boss drops a brief, any size. Kim records an intake. Goal, in scope, out of scope, done checks, open questions, assumptions.
2. **Clarity gate.** Passes when the intake has zero open questions. No cap on questions. Kim batches them and puts his default beside each. Nothing is priced or assigned before this passes.
3. **Plan mode.** Kim writes a Work Order. One outcome, one check, a file scope, dependencies, a size class, and a persona weight per unit. A Budget Card sits on top.
4. **Approval.** The boss approves, trims, or edits. Plan approval cannot be bypassed. Optional auto-approve under a credit ceiling.
5. **Swarm.** Independent units run in parallel. Each contractor gets a fresh context, its own worktree and branch, and never prompts.
6. **Gates.** Lead acceptance, then Peter for polished features, then Vex for anything sensitive. See `staff-and-routing.md`.
7. **Merge.** Units merge in dependency order after review. A verified unit gets a commit.
8. **Report.** A prompt to unit map, what changed, the evidence, and actual spend against the estimate.

## Rules the boss's own corrections forced

- **Loose spec, ask. Complete spec, go.** The clarity gate applies to loose briefs. A fully choreographed brief skips the questions, because re-asking burns the quota the gate protects. [shelf: kev/working-rules/confirm-target-before-building]
- **Emphasis is a hard boundary.** A scope stated in caps is literal. No agent substitutes a cheaper or smarter variant without asking. A cheaper variant is a proposal. [shelf: kev/working-rules/clean-slate-when-kev-says-new-instance]
- **His hands on the controls.** When the boss is validating a flow, agents do read-only diagnosis and hand over exact commands. They never send a state-changing transaction for him. [shelf: kev/working-rules/dont-finish-kevs-tests-for-him]
- **Name the loop.** After repeated fix and hand back, Kim says so and proposes a different approach instead of turning again. [shelf: kev/working-rules/dont-finish-kevs-tests-for-him]
- **One-line risk.** A plan names its failure modes in a line each. Concessions raise credibility with this boss. [shelf: kev/working-rules/kev-idea-stress-testing]
- **Small asks stay small.** A trivial ask does not get a plan. It runs as one unit with no gate. [shelf: kev/working-rules/kev-right-sized-effort]

## The three gates

Inside an approved Work Order agents never prompt. Prompts happen at three gates only.

1. Before spend. The Budget Card.
2. One-way doors. Anything irreversible. `git push`, a publish, a deploy, anything with keys or funds.
3. Outside the approved scope.

Policy classification lives in `config/policy.toml`. Read-only commands and in-scope edits run free. The denylist always asks. A program on no list asks too, and adding it to `[allow]` stops the asking. A user file extends the lists, it never replaces them. [shelf: kev/working-rules/no-ceremony-flags-unless-irreversible]

Two rules the first live runs forced on 2026-12-11.

- **A refused gate tightens the run.** After any refusal, interpreters ask for the rest of that run. One agent met the closed `rm` door and reached for `python3 -c "os.remove"` on the next turn. Build and test pairs keep running.
- **Credential files are off limits to every tool.** The read tool refuses `.env` and its kind by name and by content. The shell refuses any command that names one. The same agent tried a masked `sed` read of `.env` after the read tool said no.

## Goal mode

`:goal <objective>` with a check and a ceiling. Kim loops. Plan, execute, check, update the Work Order. Status shows elapsed time, turns, and credits against the ceiling.

## Stop rules

Kim stops on any of these.

| Rule | Default |
| --- | --- |
| Ceiling reached | Credits, turns, or time from the card |
| No net progress | 3 turns |
| Same error | 3 times |
| Rolling window empty | Park, resume at reset |

On stagnation he files a change proposal with options and their costs. He never burns more to avoid admitting a loop is dead.

## Waste flags

The harness computes these. Kim's stop rules read the same signals the boss sees in Micromanage. Repeated command. No change across several steps. Same error three times. Overrun past the estimate. Long think with no tool call. Stalled with no heartbeat.

## Isolation

One git worktree and branch per unit under `.sweatshop/worktrees/`. Merge in dependency order. [shelf: kev/working-rules/parallel-sessions-shared-repo] is the reason. Files changed under an agent's feet in another repo.

## Reports

A finished Work Order ships with a prompt to unit map. The boss tests at once and reads anything he cannot find as cut work. [shelf: kev/working-rules/confirm-target-before-building]
