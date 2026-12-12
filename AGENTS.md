# Sweaty Shop, Agent Context Index

A local first, keyboard only, vim mode Rust TUI where the boss runs a staff of agent profiles plus nameless contractors. Headless core, thin TUI client. Guiding principles are speed, verifiability, and clarity. Rust, ratatui.

## Commands
- `cargo build` — workspace
- `cargo test` — parsers, policy, budget math, router, shift replay, view snapshots, keyboard fuzz
- `cargo run -- models ping` — one live call per configured model and Jev
- `cargo run -- run "<prompt>"` — headless single agent
- `cargo run` — the TUI
- `cargo run -- keys` — the hotkey cheatsheet on its own
- `cargo run -- plan "<brief>" --yes` — Kim's intake, work order, and Budget Card, saved to its shift
- `cargo run -- order <order.json>` — run an approved order headless, merge, report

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
| Principles, vocabulary, what each one forces | `.agents/principles.md` |
| Crate layout, event flow, state of the build | `.agents/architecture.md` |
| Prompt assembly, profile layers, token meter | `.agents/context-rules.md` |
| Rules versus model calls, the judgment ratchet | `.agents/determinism.md` |
| Staff, persona weight, router, ledger | `.agents/staff-and-routing.md` |
| Credits formula, budget card, usage ledger | `.agents/budget.md` |
| Intake, clarity gate, plan mode, goal mode, swarm | `.agents/work-modes.md` |
| Views, keymap, themes, change flash, cheatsheet | `.agents/views-and-hotkeys.md` |
| Jev client, scrubber, where Jev is used | `.agents/jev.md` |
| Fetch, search, proxies, Brave | `.agents/web-tools.md` |
| Bookshelf layout and reading path | `.agents/bookshelf.md` |
| The boss's writing rules | `.agents/writing-rules.md` |

## Where Decisions Come From
Each topic file cites the bookshelf piece behind a decision as `[shelf: book/chapter/piece]`. The shelf lives at `~/dev/bookshelf`, see `.agents/bookshelf.md`.
