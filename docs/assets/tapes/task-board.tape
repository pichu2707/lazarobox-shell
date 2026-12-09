# Demo of the task board (`Ctrl+Space B`): six tasks of the fictional repo
# ~/neon (five seeded by setup.sh, one created with `n`), nine lazarobox chats
# launched from the board (one per task, each in its own worktree and tab, and
# a second one on three of them, as a split of that tab), the nine agents
# working side by side in their tiles, an approval picked on the board and answered
# in its chat with `y`, and a line typed to a tile with `i`. The first launch is shown
# whole; the others are hidden and the board is shown after each one.
# Only three requests reach the model at once (ollama.sh); the other agents
# wait in the queue and their tiles still show `running`.
# Everything runs in an isolated HOME under ~/.cache/lazarobox-board-demo/,
# rebuilt from scratch by task-board/setup.sh on every render, never the real
# ~/.config/lazarobox or ~/.local/share/lazarobox. The agents use a LOCAL
# Ollama model already installed (qwen3:1.7b by default, LZR_DEMO_MODEL to
# change it), with a 4096-token context cap: no cloud engine, no account, no
# download, and a load small enough for a machine with 8 GB of RAM.
# What they write is whatever that model answers on the day of the render.
# The wide terminal (about 190 columns) keeps nine tiles readable; the
# approval is waited for in the task column (`chat waiting`).
# Before rendering, stop the system server's copy of the model
# (`ollama stop <model>`) and start the private server, which answers the
# three agents at once, in another terminal:
#   docs/assets/tapes/task-board/ollama.sh
# Render from the repository root: vhs docs/assets/tapes/task-board.tape
# Memory: vhs builds the GIF palette inside one ffmpeg graph that holds every
# frame in RAM until the end (about 5 MB a frame at this size, several GB for
# this take; it took an 8 GB machine down). There, change Output to an .mp4,
# render, and make the GIF with a two-pass palette, which streams:
#   ffmpeg -i x.mp4 -vf "fps=3,scale=1312:-1:flags=lanczos,palettegen=max_colors=48:stats_mode=diff" pal.png
#   ffmpeg -i x.mp4 -i pal.png -lavfi "fps=3,scale=1312:-1:flags=lanczos[x];[x][1:v]paletteuse=dither=none:diff_mode=rectangle" docs/assets/task-board.gif
# (3 fps, 1312 px wide and 48 colors keep nine busy tiles under 3 MB.)
Output docs/assets/task-board.gif
Set Shell "bash"
Set FontSize 14
Set Width 1640
Set Height 800
Set Padding 16
Set Framerate 10
Set TypingSpeed 25ms
Set WaitTimeout 180s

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

# a sixth task, with one key
Sleep 1200ms
Type "n"
Sleep 500ms
Type "Run tests"
Sleep 400ms
Enter
Sleep 1000ms

# #1: a lazarobox chat in a new worktree (todo tasks come after the doing ones)
Down
Sleep 500ms
Type "a"
Sleep 1200ms
Enter
Sleep 1000ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 400ms
Type "n"
Sleep 700ms
Type "Use read_file on index.html, then add a top-10 high-score table."
Enter
Sleep 500ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 1500ms

# seven more chats, hidden while they launch: #2 to #5 (Down skips the doing
# tasks, which come first), then a second chat on #5, #4 and #3
Hide
Down 2
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on style.css, then fix the flicker of the .glow title."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Down 3
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on src/scores.js and explain parseScores."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Down 4
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on src/game.js, then sketch a start screen."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Down 5
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on README.md, then write a punchier intro."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on README.md and suggest three badges."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Down 1
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on src/game.js and name its magic numbers."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

Hide
Down 2
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Type@5ms "Use read_file on src/scores.js, then handle empty lines."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show
Sleep 1500ms

# #6, the ninth chat: it gets a shell pane below, to run a command in
Hide
Down 5
Sleep 300ms
Type "a"
Sleep 500ms
Enter
Sleep 600ms
Type "y"
Wait+Screen /n new · Del delete/
Sleep 300ms
Type "n"
Sleep 500ms
Ctrl+Space
Sleep 200ms
Type "w"
Sleep 200ms
Type "h"
Sleep 800ms
Ctrl+Space
Sleep 200ms
Type "k"
Sleep 500ms
Type@5ms "Run ls test in the shell pane with run_in_pane, then say what it shows."
Enter
Sleep 400ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 700ms
Show

# nine agents at work
Sleep 5s

# the approval comes first in the grid; with nine tiles it is too narrow to be
# answered there, so Tab picks it, Enter goes to its chat and y answers it
Hide
Wait+Screen /chat waiting \d+s/
Show
Sleep 2000ms
Tab
Sleep 1500ms
Enter
Sleep 2500ms
Type "y"
Sleep 2500ms
Ctrl+Space
Sleep 200ms
Type "B"
Sleep 1500ms

# i types a line to the picked agent
Tab
Sleep 1000ms
Type "i"
Sleep 800ms
Type "Now use read_file on test/scores.test.js and write a test for an empty list."
Sleep 500ms
Enter
Sleep 10s
