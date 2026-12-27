# Terminal interface

```sh
tidemu --app IMAGE.bin --tui
```

![The interface: the radio's screen on the left; keypad, indicators, receiver, signal generator and run controls on the right](https://github.com/joshka/tidemu/releases/download/v0.1.0/interface-receive.png)

The screen is a real image in terminals that support one ([kitty](https://sw.kovidgoyal.net/kitty/),
[Ghostty](https://ghostty.org), [iTerm2](https://iterm2.com), [WezTerm](https://wezterm.org) and those with
Sixel). Others show it with half-block characters, which needs about 166 × 67 cells for full size.
`--tui-graphics` picks one by hand. Inside tmux, `halfblocks` is the safest.

## Keys

| Key | Does |
| --- | --- |
| `0`–`9`, `*`, `#` | the same key on the radio |
| `m` or Enter | Menu |
| Esc or Backspace | Exit |
| ↑ ↓ | Up and Down |
| Space, `b` | PTT-A, PTT-B |
| `f` | flashlight side key |
| `j` | PTT on the accessory jack |
| `g` | test signal on or off |
| `p` | pause |
| `[` and `]` | half and double speed |
| `R` | remove and refit the battery |
| `s` | save a screenshot |
| `o` | load another firmware |
| `?` | help |
| `q` | quit |

Holding a key works in terminals with the kitty keyboard protocol. In others, use the mouse for long
presses: the radio's key stays down for as long as you hold the button.

## Signal and battery

Tab moves through the signal generator and battery fields. ← and → change a value, PgUp and PgDn change
it ten times as fast, and typing a number then Enter sets it.

## Loading firmware

`o` lists the `.bin` files in `$TIDEMU_IMAGES/td-h3`, or in the current folder. Tab completes a path.

- **Load** swaps the image and restarts the radio. Settings are kept.
- **Deploy** (Ctrl-T to switch) sends it through the radio's real bootloader, as a flashing tool would. It
  needs a bootloader dump: `--boot`, or `td-h3/bootloader/h3bootloader.bin` under `$TIDEMU_IMAGES`.

## Traces

Notes and `--trace-…` lines are printed when you quit, so they don't cover the screen. To follow them live,
send them to a file: `2> trace.log`.
