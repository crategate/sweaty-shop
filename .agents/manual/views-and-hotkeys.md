---
name: views-and-hotkeys
description: The views, the hands off the keyboard rule, input modes, and the keymap. Use when a key does nothing, when adding a binding, or when a popup appeared at the wrong moment.
verified: 2026-12-12
---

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

## Terminal restore

A scoped owner enables raw mode, the alternate screen, bracketed paste, and no mouse capture. It disables all of them on every exit path, panics included. Logs go to a file. Nothing prints to stdout. [shelf: skills/tui-design]
