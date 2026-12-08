# Terminal records

lazarobox runs in any terminal that sends standard keys, but a terminal counts
as **supported** only when this folder holds a record for it: a filled copy of
the checklist below, with a date, a version and a tester. No record means
"untested": it may work, and nothing here promises it.

A record is a snapshot. A new terminal version or a new lazarobox version can
change a result, so each record names both.

## Index of records

| Terminal | Status | Record |
| :-- | :-- | :-- |
| Kitty | recorded | [kitty/](kitty/README.md) |
| zutty | recorded | [zutty/](zutty/README.md) |
| Windows Terminal (WSL) | recorded | [windows-terminal/](windows-terminal/README.md) |
| WezTerm | recorded (Windows build, WSL domain) | [wezterm/](wezterm/README.md) |
| tmux | recorded (3.5a, private server, no GUI emulator) | [tmux/](tmux/README.md) |
| Warp | untested: no record; the owner reports daily use without problems (2026-12-08) | - |

Only a terminal listed in `RECORDED_TERMINALS` (`src/core/desktop.rs`) is
reported as "has a record" by `install-desktop`. Adding a terminal means a
folder here, a filled record, and that constant, in the same change.

## Known terminal quirks

- **zutty and modifyOtherKeys.** zutty reports Alt+Enter as `CSI 27;3;13~`
  while xterm modifyOtherKeys is on, a form the input library drops.
  lazarobox asks the terminal to turn that mode off at startup (and to return
  it to its initial value on exit); zutty then sends ESC LF, read as
  Alt+Ctrl+J, which inserts a newline in the chat. The Linux console and GNU
  screen are untested.
- **Windows Terminal and Alt+Enter.** Windows Terminal binds `Alt+Enter` to
  fullscreen by default, so it never reaches lazarobox. Use `Ctrl+J` for a
  newline in the chat, or add `{ "command": "unbound", "keys": "alt+enter" }`
  to `actions` in the Windows Terminal settings.
- **WezTerm and Alt+Enter.** WezTerm binds `Alt+Enter` to `ToggleFullScreen`
  by default, so it never reaches lazarobox. Use `Ctrl+J`, or add
  `{ key = "Enter", mods = "ALT", action = wezterm.action.DisableDefaultAssignment }`
  to `config.keys`.

- **tmux and Ctrl+B.** tmux's default prefix is `Ctrl+B`, so it never
  reaches lazarobox. Press it twice for one `Ctrl+B`, or move the tmux prefix
  (`set -g prefix C-a`).
- **tmux and the probe key.** Inside tmux (`TERM_PROGRAM=tmux` or `TMUX` set)
  the first-run prefix probe is stored under `tmux (<emulator>)`, for example
  `tmux (kitty)`, so each outer emulator probes on its own. The emulator comes
  from the same checks as outside tmux (`WT_SESSION`, `KITTY_WINDOW_ID`,
  `WEZTERM_EXECUTABLE`, ...), ignoring tmux's own `TERM_PROGRAM` and `TERM`.
  Inside tmux only those variables name the row (there is no process walk: the
  tmux server is daemonized and reparented, so the walk would not reach the
  emulator); with none found, or over ssh, the key is plain `tmux`. The key
  only names the row; it does not decide the probe result. Limits: tmux's
  default `update-environment` refreshes `SSH_CONNECTION`, so panes made after
  an ssh attach use plain `tmux` (an extra probe, not breakage); the tmux server inherits those variables from the shell that
  started it, so they may name the terminal of the first attach, not the
  current one; the key is fixed at startup, so a re-attach from another
  emulator does not change it until lazarobox restarts; and rows stored under
  `tmux` before this change no longer match, so those users probe once more.
- **tmux and copy.** With the default `set-clipboard external`, tmux drops the
  OSC 52 that `y` sends: use `set -g set-clipboard on`, or have `wl-copy` or
  `xclip` installed. Whenever `TMUX` is set, the notice says so:
  `No paste? In tmux, set -g set-clipboard on (OSC 52 sent)`.
- **tmux and truecolor.** Truecolor needs
  `set -as terminal-features 'xterm*:RGB'` when the outer `TERM` is
  `xterm-256color`.

## Record header

Copy this table to the top of the record and fill it in.

| Field | Value |
| :-- | :-- |
| Terminal | |
| Terminal version | |
| OS | |
| WSL (yes/no, distro) | |
| Multiplexer (none, tmux, zellij) | |
| Keyboard layout | |
| lazarobox version | |
| Date | |
| Tester | |

## Checklist

Result is `pass`, `fail`, `n.a.` or `pending`. Put what you saw in the note,
above all for every `fail`.

| Item | Result | Note |
| :-- | :-- | :-- |
| `Ctrl+Space` prefix arrives (status bar lists the keys) | pending | |
| `Ctrl+Space` twice sends NUL to the pane | pending | |
| `Ctrl+]` works as the prefix alias, and twice sends 0x1D | pending | |
| First-run prefix probe result (`pass`, `alias` or `missed`) | pending | |
| `Alt+Enter` and `Ctrl+J` insert a newline in chat | pending | |
| `Ctrl+S`, `Ctrl+O`, `Ctrl+Y`, `Ctrl+B`, `Ctrl+R`, `Ctrl+G` reach the app | pending | |
| `Alt+Up` / `Alt+Down` (orchestrator; only once it ships) | pending | |
| Copy (`y`): which notice shows, and does it paste elsewhere (OSC 52 / tool) | pending | |
| Mouse: click, wheel, native selection modifier | pending | |
| Bracketed paste and focus in/out | pending | |
| Truecolor and box-drawing glyphs | pending | |
| Glyph width of the tool mark (once model-marks ships) | pending | |
| `install-desktop` launcher, or the WSL start | pending | |
| Windows clipboard (`powershell.exe`, else `clip.exe`) pastes the exact text, no `<feff>` (WSL only) | pending | |

## Adding a record

1. Create `docs/terminals/<terminal>/` with a `README.md` that links the
   records, and one file per run named `<version>-<date>.md`.
2. Paste the header and the checklist, then fill every row. Do not leave a
   row blank: use `n.a.` with a reason.
3. Update the index above.
4. Add the terminal name to `RECORDED_TERMINALS` in the same change.
