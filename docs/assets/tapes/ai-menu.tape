# The AI menu (Ctrl+Space m) and its tabs: Settings, then Models (browse the
# task rows, open the chat row's engine and model picker), Tools, Connectors
# and Chat, then leave without saving. Nothing is chosen, saved, downloaded or
# installed.
# It reuses the isolated demo of the task board: task-board/setup.sh rebuilds
# a HOME of its own under ~/.cache/lazarobox-board-demo/ on every render (never
# the real ~/.config/lazarobox or ~/.local/share/lazarobox), with one local
# Ollama model and local only on, so the picker lists no cloud engine.
# Start the private server first, in another terminal, so the Models tab
# shows the installed models (no model is loaded; it only lists them):
#   docs/assets/tapes/task-board/ollama.sh
# Render from the repository root: vhs docs/assets/tapes/ai-menu.tape
# The GIF in the repository was made from an MP4 render with the two-pass
# palette described in task-board.tape (fps=10), to keep the memory low.
Output docs/assets/ai-menu.gif
Set Shell "bash"
Set FontSize 16
Set Width 1100
Set Height 600
Set Padding 16
Set Framerate 12
Set TypingSpeed 35ms

Hide
Type "docs/assets/tapes/task-board/setup.sh >/dev/null && curl -sf http://127.0.0.1:11500/api/version >/dev/null && docs/assets/tapes/task-board/start.sh"
Enter
Sleep 3s
Show

Sleep 1s
# open the menu: Ctrl+Space m (it opens on Settings)
Ctrl+Space
Sleep 400ms
Type "m"
Sleep 2500ms
# Tab goes to the next tab: Models
Tab
Sleep 2s
# browse the task rows
Type@450ms "jjjjjjj"
Sleep 800ms
Type@450ms "kkkk"
Sleep 800ms
# chat row: Enter opens its engine picker, Enter again its models
Enter
Sleep 2s
Enter
Sleep 2s
Type@500ms "jj"
Sleep 800ms
Type@500ms "kk"
Sleep 1s
# back out level by level, nothing chosen
Escape
Sleep 800ms
Escape
Sleep 1200ms
# the other tabs: Tools, Connectors and Chat
Tab
Sleep 2500ms
Tab
Sleep 1800ms
Tab
Sleep 2s
# close without saving
Escape
Sleep 1500ms
