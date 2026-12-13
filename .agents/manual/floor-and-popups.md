---
name: floor-and-popups
description: What live use settled for the desk, the Shop Floor, the popups, and the notices. Use when a popup, a notice, or a picker behaves oddly.
verified: 2026-12-12
---

# The Floor and the Popups

The Desk, the Shop Floor, and every popup. Each line here was a real fault, seen live.

## What the build settled

- The screen paints once before the loop waits. A desk that is already there is a desk that works.
- A landed block wraps once per width and stays wrapped. Only the tail of a reply on its way in is wrapped on a draw, so a long stream costs what a short one does.
- The composer grows with its draft and stops at a third of the screen. Past that it scrolls around the cursor. A giant paste costs what a short draft costs.
- On the floor with focus, `Enter` jumps to the row's agent and sends nothing, and `x` stops that row's agent.
- A notice stays four seconds, longer by a second and a fifth for every line it has. The hotkeys and `:help` page in a popup over the whole body, never over the composer.
- `SWEATSHOP_CHEATSHEET` set to `off`, `popup`, or `window` overrides the file. It is for a scripted session over ssh.
- A frozen view takes no clock. Keys still repaint it.
- A fresh thread starts on the first model of the catalog at effort `high` where the model has it. Nobody owns that choice. The boss or the router makes it.
- On a terminal without the kitty key protocol, an Esc that lands in one read with the key after it reads as an Alt chord. Kitty and foot send Esc on its own.
- `<Space>p` or `:plan` turns the draft into a work order. With questions open, the draft is the answer instead.
- The work order popup. The card, each risk, then a line a unit with its price. `Space` trims a unit and what depends on it, `a` approves, `r` sends it back with a note. On a running order `m` brings the unit under the cursor back, `R` starts a stopped order again, and `o` reads the report.
- `<Space>q` or `:clarity` opens Chuma's questions, each with his default under it. `a` takes every default.
- `<Space>Q` opens unresolved worker questions. `j` and `k` select, `a` accepts the selected default, and `r` opens a reply composer. Events never open this view. An unresolved indicator survives worker completion, and an answer applies to later work.
- `<Space>,` or `:settings`. Keys and tunables. `Enter` changes the row under the cursor. A key is typed into a hidden editor that shows eight stars and nothing else.
- Every popup opens on a key, and only in NORMAL. None of them covers the composer. A key typed in the hidden editor lives in that editor's buffer and nowhere else.
- A still desk takes no clock. The frame timer is set only when the throttle held a frame back. Before that the Shop repainted about 150 times a second at idle.
