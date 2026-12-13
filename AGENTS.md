# Sweaty Shop, Agent Context Index

A local first, keyboard only, vim mode Rust TUI where the boss runs a staff of agent profiles plus nameless contractors. Headless core, thin TUI client. Guiding principles are speed, verifiability, and clarity. Rust, ratatui.

## Commands
- `cargo build` builds the workspace
- `cargo test` covers parsers, policy, budget math, router, shift replay, view snapshots, keyboard fuzz
- `cargo run -- models ping` makes one live call per configured model and Jev
- `cargo run -- run "<prompt>"` answers one prompt headless
- `cargo run` opens the TUI
- `cargo run -- keys` prints the hotkey cheatsheet on its own
- `cargo run -- plan "<brief>" --yes` takes Chuma's intake, work order, and Budget Card, and saves them to its shift
- `cargo run -- order <order.json>` executes an approved order headless, merges, and reports
- `cargo run -- memory resume --shift <id>` prints a bounded continuation capsule

## Non-Negotiable Invariants
1. **Hands off the keyboard.** In INSERT, no async event changes the mode, moves focus, drops or rebinds a key, or covers the composer. The mode changes only on the boss's own key. Fuzz tested.
2. **One input owner.** Exactly one reader owns crossterm events. Nothing else reads the terminal.
3. **Context is a budget.** Every prompt section is metered. Only matched pieces load. Keep this file under 65 lines.
4. **Spend is approved, then hands off.** Nothing runs outside an approved Work Order and Budget Card. Plan approval cannot be bypassed by any setting.
5. **Checks over opinions.** A unit's done state is a command wherever one can exist. Never weaken a test to pass.
6. **Move toward determinism.** Prefer a rule, a parser, or a script over a model call. Flag every judgment-only check.
7. **Secrets never move.** Keys live in `~/.config/llm/api-keys.env`. Never in the repo, logs, shift files, or a Jev state.
8. **Restore the terminal.** Everything the app enables gets disabled on every exit path, panics included.
9. **The boss pushes his own git.** `git push` always needs a sign-off. Agents never commit unless told.
10. **Writing for the boss.** No em-dashes. No repeated verbs across a scan column. No stock phrasing.

## Progressive Disclosure, Read ONLY What Matches Your Task
| Task Area | File to Read |
| :--- | :--- |
| Principles, vocabulary, what each one forces | `.agents/manual/principles.md` |
| Crate layout, modules, event flow, threads | `.agents/build/architecture.md` |
| Data on disk, what is built and what is not | `.agents/build/data-and-build-state.md` |
| Memory modules, schemas, closeout implementation | `.agents/build/memory.md` |
| Prompt assembly, profile layers, token meter | `.agents/manual/context-rules.md` |
| Resume, journals, search, import, debrief | `.agents/manual/memory.md` |
| Rules versus model calls, the judgment ratchet | `.agents/manual/determinism.md` |
| Staff, profiles, guides, persona weight, gates | `.agents/manual/staff-and-routing.md` |
| Router, priors, failover, results ledger | `.agents/manual/router.md` |
| Credits formula, budget card, usage ledger | `.agents/manual/budget.md` |
| Intake, clarity gate, plan mode, questions on the way | `.agents/manual/work-modes.md` |
| The three gates, command classification | `.agents/manual/policy-gates.md` |
| Goal mode, stop rules, waste flags | `.agents/manual/goal-and-stop-rules.md` |
| Swarm, worktrees, gates, merge, ceilings | `.agents/manual/swarm-isolation.md` |
| Keys, settings, headless commands | `.agents/manual/operating-the-shop.md` |
| Views, input modes, keymap, cheatsheet | `.agents/manual/views-and-hotkeys.md` |
| Motion, state colors, change flash, micromanage | `.agents/manual/attention-and-motion.md` |
| Desk, floor, popups, notices | `.agents/manual/floor-and-popups.md` |
| Jev client, scrubber, where Jev is used | `.agents/manual/jev.md` |
| Fetch, search, proxies, Brave | `.agents/manual/web-tools.md` |
| Bookshelf, publishing, how the Shop remembers | `.agents/manual/bookshelf.md` |
| The boss's writing rules | `.agents/manual/writing-rules.md` |
| The floor protocol, then one member's guide | `~/dev/bookshelf/staff/README.md`, then `staff/<id>/README.md` |

## Where Decisions Come From
Each topic file cites the bookshelf piece behind a decision as `[shelf: book/chapter/piece]`. The shelf lives at `~/dev/bookshelf`, see `.agents/manual/bookshelf.md`.
`.agents/manual/` and `.agents/build/` publish to the shelf as `sweaty-shop/manual/` and `sweaty-shop/build/`. Edit here, then run `python3 -I ~/dev/bookshelf/_tools/publish_shop.py`.
