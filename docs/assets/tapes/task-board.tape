# Demo of the task board (`Ctrl+Space B`): three tasks of the fictional repo
# ~/neon, a lazarobox chat launched for each one from the board (each in its
# own worktree and tab), the three agents working side by side in their
# tiles, an approval answered from the board with `y`, and a line typed to a
# tile with `i`.
# Everything runs in an isolated HOME under ~/.cache/lazarobox-board-demo/,
# rebuilt from scratch by task-board/setup.sh on every render, never the real
# ~/.config/lazarobox or ~/.local/share/lazarobox. The agents use a LOCAL
# Ollama model already installed (qwen3:1.7b by default, LZR_DEMO_MODEL to
# change it), with a 4096-token context cap: no cloud engine, no account, no
# download, and a load small enough for a machine with 8 GB of RAM.
# What they write is whatever that model answers on the day of the render.
# The tiles must be wide enough to show the whole approval, hence the wide
# terminal (about 175 columns).
# Before rendering, stop the system server's copy of the model
# (`ollama stop <model>`) and start the private server, which answers the
# three agents at once, in another terminal:
#   docs/assets/tapes/task-board/ollama.sh
# Render from the repository root: vhs docs/assets/tapes/task-board.tape
# Memory: vhs builds the GIF palette inside one ffmpeg graph that holds every
# frame in RAM until the end (about 5 MB a frame at this size, several GB for
# this take; it took an 8 GB machine down). There, change Output to an .mp4,
# render, and make the GIF with a two-pass palette, which streams:
#   ffmpeg -i x.mp4 -vf "fps=6,palettegen=max_colors=128:stats_mode=diff" pal.png
#   ffmpeg -i x.mp4 -i pal.png -lavfi "fps=6[x];[x][1:v]paletteuse=dither=none:diff_mode=rectangle" docs/assets/task-board.gif
Output docs/assets/task-board.gif
Set Shell "bash"
Set FontSize 14
Set Width 1640
Set Height 800
Set Padding 16
Set Framerate 10
Set TypingSpeed 25ms
Set WaitTimeout 120s

Hide
Type "docs/assets/tapes/task-board/setup.sh >/dev/null && curl -sf http://127.0.0.1:11500/api/version >/dev/null && docs/assets/tapes/task-board/start.sh"
Enter
Sleep 3s
# the first Ctrl+Space also answers the prefix check of a new HOME
Ctrl+Space
Sleep 300ms
Type "B"
Wait+Screen /Supervise/
Sleep 500ms
Show

# a third task, with one key
Sleep 1500ms
Type "n"
Sleep 600ms
Type "Run tests"
Sleep 500ms
Enter
Sleep 1200ms

# #1: a lazarobox chat in a new worktree
Down
Sleep 600ms
Type "a"
Sleep 1500ms
Enter
Sleep 1200ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 400ms
Type "n"
Sleep 800ms
Type "Use read_file on index.html, then write a top-10 high-score table for it, styled in neon."
Enter
Sleep 600ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 2s

# #2
Down
Sleep 300ms
Down
Sleep 500ms
Type "a"
Sleep 800ms
Enter
Sleep 800ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 400ms
Type "n"
Sleep 800ms
Type "Use read_file on style.css, then fix the flicker of the .glow title."
Enter
Sleep 600ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 2s

# #3: its chat gets a shell pane below, to run a command in
Down
Sleep 300ms
Down
Sleep 500ms
Type "a"
Sleep 800ms
Enter
Sleep 800ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 400ms
Type "n"
Sleep 600ms
Ctrl+Space
Sleep 200ms
Type "w"
Sleep 200ms
Type "h"
Sleep 800ms
Ctrl+Space
Sleep 200ms
Type "k"
Sleep 600ms
Type "Run ls test in the shell pane with run_in_pane, then say what it shows."
Enter
Sleep 600ms
Ctrl+Space
Sleep 200ms
Type "B"

# the approval shows whole in its tile: Tab picks it, y answers it
Wait+Screen /waiting \d+s · run in pane/
Sleep 2500ms
Tab
Sleep 1800ms
Type "y"
Sleep 4s

# i types a line to the picked agent
Type "i"
Sleep 800ms
Type "Now use read_file on test/scores.test.js and write a test for an empty list."
Sleep 500ms
Enter
Sleep 14s
