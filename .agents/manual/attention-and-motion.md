---
name: attention-and-motion
description: Where motion is allowed, the states and their colors, the change flash, Micromanage, and follow mode. Use when adding an animation, a state, or a flash.
verified: 2026-12-12
---

# Attention and Motion

Motion and flash only where something changed. Every state has a word, so color is never the only signal. [shelf: skills/tui-design]

## Attention is earned

- Motion and flash only where something changed. The rest is still and dim.
- Running is a slow shimmer. Needs the boss is an orange pulse. Stalled is a red blink. Benched is steady yellow. Done and idle are still.
- Asking is a violet double knock. An agent raised a question and went on with its default. It sorts under needs you and above a stall, and its word sits still for most of each period.
- Trouble sorts to the top of the Shop Floor.
- Status is never color alone. Each state also has a word.
- Animation never delays input and never hides the final state. A `reduce_motion` setting turns every fade into a plain step. [shelf: skills/tui-design]
- The look the boss approved is frozen. A refactor must reproduce it exactly. [shelf: kev/working-rules/visual-fx-standards]

## Change flash

The designers' first call. Every value is a token in the theme file.

| Token | Default | Effect |
| --- | --- | --- |
| `flash_line` | `base02` | A changed line gets a lighter background |
| `flash_line_ms` | 600 | Then fades to normal |
| `flash_char` | `yellow` | A changed character inverts to an accent background |
| `flash_char_text` | `base03` | With dark text on it |
| `flash_char_ms` | 400 | Then fades |
| `flash_remove` | `red` | A removed line flashes red tinted |

Five fade steps. A ticker runs only while something is fading.

## Micromanage

Starts as a diff pane on the left and the reasoning column on the right, 28 columns, dim violet. The live whole file view is the next step and the boss's call once he has used both. Line numbers and a sign gutter stay reserved, so text never shifts.

## Follow mode

Auto-follow only while the boss is at the bottom. Scrolling back stops it. `G` returns to live. [shelf: skills/tui-design]
