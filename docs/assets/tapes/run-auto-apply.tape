# Demo of lazarobox's run-mode auto-apply: `a` in the review of the first file
# batch approves it and turns auto-apply on for the conversation, the next batch
# applies with no review (the pane says `applied without review: ...` and wears
# the red RUN+A badge), and `/applied` lists it and opens its document.
# There is no real model: the engine is auto-apply-demo-engine.py, next to this
# tape, a scripted Ollama-compatible server on 127.0.0.1:11555 that answers the
# three prompts below with write_file + propose_batch. No network, no keys.
# Needs ~/.cache/lazarobox-gif-demo/start-auto-apply.sh, a launcher that:
#   1. starts `python3 -I docs/assets/tapes/auto-apply-demo-engine.py 11555`
#      in the background and stops it when lazarobox exits;
#   2. empties an isolated demo folder (no notes.md, todo.md or changelog.md)
#      and the isolated data dir, then runs lazarobox from that folder with an
#      isolated XDG config holding
#        [ai]  engine = "ollama", model = "demo:7b"
#        [ai.servers.ollama]  port = 11555
#        [ai.tools]  enabled = true, write = true, approval = "run"
# Render from the repository root: vhs docs/assets/tapes/run-auto-apply.tape
Output docs/assets/run-auto-apply.gif
Set Shell "bash"
Set FontSize 16
Set Width 1100
Set Height 600
Set Padding 16
Set Framerate 12
Set TypingSpeed 35ms
Set WaitTimeout 60s

Hide
Type "~/.cache/lazarobox-gif-demo/start-auto-apply.sh"
Enter
Sleep 3s
Show

Sleep 1s
Ctrl+Space
Sleep 300ms
Type "c"
Sleep 1500ms
Type "n"
Sleep 1500ms
Type "Create notes.md with a short note."
Sleep 500ms
Enter
# The first batch asks: a approves it and turns auto-apply on.
Wait+Screen /a approve\+auto-apply/
Sleep 2500ms
Type "a"
Wait+Screen /Auto-apply is on/
Sleep 2s
# The next batches apply with no review.
Type "Add todo.md with two tasks."
Sleep 500ms
Enter
Wait+Screen /applied without review: todo/
Sleep 2500ms
Type "Add changelog.md with one entry."
Sleep 500ms
Enter
Wait+Screen /applied without review: changelog/
Sleep 2500ms
# /applied lists them and opens the document of one, read-only.
Type "/applied"
Sleep 500ms
Enter
Sleep 2500ms
Enter
Sleep 3s
Escape
Sleep 1500ms
Escape
Sleep 1s
