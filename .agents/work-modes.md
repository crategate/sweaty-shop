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

## What the build settled

Checked live on a scratch repo, 2026-12-12, with GLM on every line.

- **Small asks stay small, by rule.** Kim's intake ends in a small flag or in an intake with questions. `kim::gate` reads it, and no model judges it twice. A trivial ask goes straight back to the draft. A complete one goes to the plan. A loose one opens the questions. Up to four rounds.
- **Questions are answered in a template.** Each carries an id and Kim's default. `q1: yes` on a line is an answer. A blank line takes the default. A reply in free words goes back to Kim.
- **The plan is validated before the boss sees it.** One outcome and one check a unit, a known lead, an acyclic graph, a ceiling above zero. A plan that fails goes back to Kim once with the report.
- **Kim writes units. The router prices them.** Each unit gets a work line and a line a gate, and the card is the sum.
- **A thinking model can think past its output.** An intake spent 8,192 tokens on reasoning and wrote nothing. The vendor called it a normal stop. The harness calls it what it is, and Kim gets one more try on a short fuse.
- **A new message leaves the old reasoning out.** GLM answered an empty turn when an earlier tool loop came back with its reasoning. Only a loop in progress carries its own.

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

Three more the first live swarms forced on 2026-12-12. Each was a refusal of ordinary work, and each refusal shut `python3` off for the rest of the run.

- **`2>&1` moves output.** It is no operator. The `1` was read as a program.
- **A heredoc body is data.** It is never judged as a command. A delimiter in quotes, `<<'EOF'`, keeps it literal. Without quotes the shell runs `$( )` and backticks inside the body, so one of those asks.
- **A `for` loop lists words.** The variable and its words are not a command. The body sits after `do` and is judged there. The variable was read as a program, twice.
- **`cd` and the git a reviewer reads run free.** `cd` only moves the shell for the rest of its own line. `ls-tree`, `cat-file`, `rev-list`, `merge-tree`, `name-rev`, `show-ref`, and `for-each-ref` write no ref and no file.

## Goal mode

`:goal <objective>` with a check and a ceiling. Kim loops. Plan, execute, check. [shelf: harness/modes/kimi-goal-and-plan]

- The check is the first `done_checks` line of the intake that starts with a known program.
- The ceiling is three times the first round's estimate. Three rounds at most.
- Each round is a swarm. When it ends, the check runs in the boss's own tree. A pass ends the goal. A fail plans the next round, and that plan waits for the boss like any other.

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

One git worktree and branch per unit under `.sweatshop/worktrees/<unit>`, on `sweatshop/<unit>`. `.sweatshop/` goes into `.git/info/exclude`, so it never shows in a status. [shelf: kev/working-rules/parallel-sessions-shared-repo] is the reason. Files changed under an agent's feet in another repo.

- **A unit is cut from the tree as it stands when it starts.** HEAD, or a snapshot commit when the boss has uncommitted work. Never from one commit fixed at the start of the order. Live, a unit could not find work that had already merged, and its contractor spent nine turns walking the history for it.
- **A unit starts only once what it depends on is merged.** Accepted is not enough. Live, in the mode where the boss merges, two dependents started the moment their dependency was accepted, before the merge landed, and were cut from a tree without it.
- **A contractor carries the lean tools.** Read, list, search, edit, write, bash. No bookshelf, no web. Its card says the tree already holds what it depends on and to stay in it.
- **Nobody answers a contractor.** A tool that would ask is refused, and the refusal says so.
- **The harness runs the check.** Its exit code is the only thing that says a unit is done. The contractor runs it too, before it says it is done.
- **A unit that changes nothing still passes its gate.** Nothing is committed for it, and its merge changes nothing. The first version passed `-A` to git after `--`, so a unit that only verified the work could not be recorded.
- **Gates.** The lead reads the diff and ends on `VERDICT: accept` or `VERDICT: reopen`. The last such line wins. No verdict line counts as a reopen. A reopened unit goes again with the finding on its card, every gate included. Two attempts, then the unit is named as failed and what waited on it is skipped.
- **Merge.** The boss's latest tree goes under the unit first, so a conflict lands in the contractor's worktree. A clean tree gets `git merge --no-ff` and the worktree goes. A dirty tree gets the change applied and nothing committed. `merge = "ask"` waits for the boss's `m`, and `auto` brings each unit back on its own. A unit already back stays back when asked again. In ask mode the next wave waits for that merge, so what depends on a unit is always in the tree it is cut from.
- **Windows.** A unit whose model has no window left parks until the window frees. Under headroom it moves to another provider, never one that spends money the boss did not see on the card.
- **Ceilings.** The order stops at the credits, dollars, turns, or minutes on the card. A contractor stops at 150 percent of its unit estimate, and the rest of the order keeps its budget. The estimate has to be true for that to be fair. See `budget.md`.

## Keys and settings

`<Space>,` or `:settings`. Keys on top, each with its environment name and where it stands. The Shop tunables under them, and the row under the cursor explains itself in full.

- `Enter` on a key row opens a hidden editor. What is typed lives in the editor's own buffer. It is never echoed, never drawn as dots per key, never in the draft, the log, or a shift file. Eight stars and nothing else.
- `Enter` writes the line to `~/.config/llm/api-keys.env`, replacing the old value or adding it. The file is written whole and renamed, mode 0600. An empty entry clears the key.
- `SWEATSHOP_SECRETS_FILE` points the Shop at another key file. It is for a test or a second machine.
- A Shop row takes a new value the same way. It lands in `~/.config/sweatshop/shop.toml` with the comments around it kept, and it takes effect at once.

## Headless

- `sweatshop plan "<brief>" --yes` reads the brief, asks on the terminal when Kim has questions, validates, prices, and saves `order.json` in its shift.
- `sweatshop order <order.json>` runs an approved order, brings each verified unit back, prints the report, and exits nonzero when a unit did not finish.

## Reports

A finished Work Order ships with a prompt to unit map. The boss tests at once and reads anything he cannot find as cut work. [shelf: kev/working-rules/confirm-target-before-building]
