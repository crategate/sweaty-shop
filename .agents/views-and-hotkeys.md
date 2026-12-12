# Views and Hotkeys

Three views over one live stream. Input modes are vim's. The Desk is light, the watching views are dark. [shelf: skills/tui-design]

## Views

| View | What it is | Theme |
| --- | --- | --- |
| **Desk** | The boss's conversation. With the Shop Floor in the right gutter | Solarized Light |
| **Shop Floor** | Right gutter, one row per agent. Collapses to a one line strip under 110 columns. `Ctrl+t` toggles | Same as the Desk |
| **Catwalk** | The gutter takes the main area. One tile per active agent in a stable grid | Solarized Dark |
| **Micromanage** | One agent at full detail. Vitals header, the file it is touching, the reasoning column beside it | Solarized Dark |

`<Space>c` opens the Catwalk. `Enter` on a tile opens Micromanage. `Esc` climbs back one level. `H` and `L` hop between agents. Dracula ships as an alternate dark theme file.

## Hands off the keyboard

The boss's rule, after a harness stole his keystrokes mid-sentence. Enforced, not hoped for.

1. While in INSERT, an async event may only append to the transcript, the Shop Floor, and the tray count. It may not touch mode, focus, the draft, or the keymap.
2. The mode changes only on a key the boss pressed.
3. Sign-offs queue in the tray. They never open a modal over the composer.
4. Keystrokes queue unbounded. None are dropped, none reordered.
5. The draft saves on every change, survives a crash, and has full undo. Undo is the first recovery move. [shelf: kev/machine-and-tools/zcode-cli-lost-input-recovery]

A fuzz test fires an async storm between keystrokes and asserts mode, focus, and draft text are untouched.

## One input owner

- Exactly one task reads crossterm events. No mixing of `EventStream` with `read`.
- One physical press submits once. Key release events are ignored. [shelf: skills/tui-design]
- Never assume `Ctrl+I` differs from `Tab` or `Ctrl+M` from `Enter`.
- Bracketed paste is a text event. A pasted newline never sends.
- `Ctrl+c` is handled deliberately in raw mode. In INSERT it does nothing destructive.

## Input modes

| Mode | Keys | Exits |
| --- | --- | --- |
| NORMAL | Navigation, leaders, one-key actions | `i` `a` `o` to INSERT, `:` to COMMAND |
| INSERT | The composer. All printable keys are text | `Esc`, which also saves the draft |
| COMMAND | Vim style command line with history and `Tab` completion | `Esc`, or `Enter` to run |

`Enter` in INSERT is a newline. Send is `Esc` then `Enter`. One line in the keymap flips it to Enter-sends.

## Keymap

`config/keymap.toml`. Data, not code. An override at `~/.config/sweatshop/keymap.toml` wins.

```toml
[[normal]]
keys = "<Space> c"
action = "Catwalk"
desc = "open the catwalk"
group = "Watch"
```

Keys. Single characters as typed. `C-` for control. Specials in angle brackets, `<Space> <Enter> <Esc> <Tab> <Up> <PgDn>`. A chord is a sequence separated by spaces. Pending chords time out after 300ms, as in vim.

The cheatsheet is generated from this file, so it cannot drift.

### Keys the boss brought from his nvim

`<Space>` leader with instant hints, `Ctrl+hjkl` to move focus, a fuzzy picker, relative jump keys, and a file tree on a single toggle. [shelf: sweaty-shop/decisions/sweaty-shop-kickoff-research]

## Cheatsheet

Opens in its own terminal window on every launch. Foot and kitty launchers are detected. Anything else falls back to an in-app popup. `<Space>?` reopens it.

## Attention is earned

- Motion and flash only where something changed. The rest is still and dim.
- Running is a slow shimmer. Needs the boss is an orange pulse. Stalled is a red blink. Benched is steady yellow. Done and idle are still.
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

## Terminal restore

A scoped owner enables raw mode, the alternate screen, bracketed paste, and no mouse capture. It disables all of them on every exit path, panics included. Logs go to a file. Nothing prints to stdout. [shelf: skills/tui-design]
