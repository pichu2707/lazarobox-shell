#!/usr/bin/env bash
# DEMO of the task board with agents at work. One command:
#     ./demo.sh
# It runs the release binary of this checkout in a throwaway HOME,
# inside a private tmux server, against a scripted stand-in engine on
# 127.0.0.1, with stand-ins for `claude` and `gemini`. No account, key, model,
# GPU or network. The script types the setup keys for you, then attaches; all
# it started and its run folder are removed when lazarobox exits.
#     DEMO_DETACHED=1 ./demo.sh   sets up without attaching and waits (tests)
set -eu

DIR=$(cd "$(dirname "$0")" && pwd)
BIN=${DEMO_BIN:-$DIR/../../target/release/lazarobox-shell}
[ -x "$BIN" ] || { echo "missing $BIN; run cargo build --release in the repository" >&2; exit 1; }
for need in tmux node python3 git zsh; do
  command -v "$need" >/dev/null || { echo "$need is needed" >&2; exit 1; }
done
NODE=$(command -v node)
if [ -z "${DEMO_DETACHED:-}" ] && [ ! -t 0 ]; then
  echo "run this from a terminal" >&2
  exit 1
fi

RUN=$(mktemp -d "$DIR/run.XXXXXX")
H=$RUN/home
P=$H/shop
SOCK=$RUN/t.sock
ENGINE=
tm() { env -u TMUX tmux -S "$SOCK" -f /dev/null "$@"; }
cleanup() {
  trap '' INT TERM HUP
  tm kill-server 2>/dev/null || true
  [ -z "$ENGINE" ] || kill "$ENGINE" 2>/dev/null || true
  # The programs of the panes write their last after the hang up.
  sleep 1
  rm -rf "$RUN"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

mkdir -p "$H/.config/lazarobox" "$H/.local/share" "$H/.local/state" "$H/.cache" "$RUN/bin" \
  "$P/.lzr" "$P/src" "$P/test"
chmod 700 "$H/.config/lazarobox"
ln -s "$(readlink -f "$NODE")" "$RUN/bin/node"

# Stand-in `claude`: keeps moving. Stand-in `gemini`: says a little, then is quiet.
cat >"$RUN/bin/claude" <<'JS'
#!/usr/bin/env node
if (process.argv.slice(2).some((a) => a.startsWith("-"))) process.exit(0);
const steps = ["reading src/products.js", "editing src/header.js", "running tests (simulated): 12 passed",
  "reading test/cart.test.js", "editing src/styles.css", "running tests (simulated): 13 passed"];
let n = 0;
console.log("stand-in claude: not a real agent (Ctrl+C ends it)");
setInterval(() => console.log(`claude step ${n + 1}: ${steps[n++ % steps.length]}`), 2500);
JS
cat >"$RUN/bin/gemini" <<'JS'
#!/usr/bin/env node
if (process.argv.slice(2).some((a) => a.startsWith("-"))) process.exit(0);
const steps = ["reading README.md", "reading src/cart.js", "thinking about the empty cart case... (stays quiet now)"];
let n = 0;
console.log("stand-in gemini: not a real agent (Ctrl+C ends it)");
const t = setInterval(() => { console.log(`gemini: ${steps[n++]}`); if (n === steps.length) clearInterval(t); }, 1500);
setInterval(() => {}, 1 << 30);
JS
chmod +x "$RUN/bin/claude" "$RUN/bin/gemini"

cat >"$H/.zshrc" <<EOF_ZSH
export PATH="$RUN/bin:/usr/bin:/bin"
PROMPT='demo %1~ %# '
EOF_ZSH

# The sample project.
cat >"$P/README.md" <<'TXT'
# shop

A tiny sample shop (demo project).
TXT
cat >"$P/src/products.js" <<'TXT'
export const products = [{ name: "Mug", price: 8.1 }, { name: "Shirt", price: 19.2 }];
TXT
cat >"$P/src/cart.js" <<'TXT'
export const total = (items) => items.reduce((sum, i) => sum + i.price, 0);
TXT
cat >"$P/src/search.js" <<'TXT'
export const search = (list, q) => list.filter((p) => p.name.includes(q));
TXT
cat >"$P/test/search.test.js" <<'TXT'
import { test } from "node:test";
import { search } from "../src/search.js";

test("finds nothing in an empty list", () => search([], "a"));
TXT
printf '{ "type": "module" }\n' >"$P/package.json"
printf '.lzr/\n' >"$P/.gitignore"
git() { env HOME="$H" GIT_CONFIG_NOSYSTEM=1 git "$@"; }
git -C "$P" init -q -b main
git -C "$P" config user.name "Demo"
git -C "$P" config user.email demo@example.invalid
git -C "$P" add -A
git -C "$P" commit -q -m "chore: start"

NOW=$(date +%s)
task() {
  printf '    {"created": %s, "id": %s, "launches": [], "note": "", "state": "%s", "title": "%s", "updated": %s}' \
    "$NOW" "$1" "$2" "$3" "$NOW"
}
{
  printf '{\n  "next_id": 7,\n  "rev": 6,\n  "tasks": [\n'
  task 1 todo "Add search to the product list"; printf ',\n'
  task 2 todo "Fix the total rounding"; printf ',\n'
  task 3 todo "Write tests for the cart"; printf ',\n'
  task 4 review "Update the README setup steps"; printf ',\n'
  task 5 todo "Add a dark mode toggle"; printf ',\n'
  task 6 done "Set up the project"
  printf '\n  ],\n  "version": 1\n}\n'
} >"$P/.lzr/tasks.json"

python3 -I "$DIR/engine.py" "$RUN/port" &
ENGINE=$!
for _ in $(seq 50); do [ -s "$RUN/port" ] && break; sleep 0.1; done
PORT=$(cat "$RUN/port")

cat >"$H/.config/lazarobox/config.toml" <<EOF_TOML
# Throwaway demo config: the only engine is the stand-in on 127.0.0.1.
[ai]
engine = "ollama"
model = "standin-coder:7b"
local_only = true
notify_sound = false

[ai.tasks.chat]
engine = "ollama"
model = "standin-coder:7b"

[ai.servers.ollama]
port = $PORT
[ai.servers.llamacpp]
port = $PORT
[ai.servers.lmstudio]
port = $PORT
[ai.servers.vllm]
port = $PORT

[ai.memory]
enabled = false

[ai.tools]
enabled = true
write = true
approval = "ask"

[notices]
star = false

[updates]
check = false
EOF_TOML

COLS=${DEMO_COLS:-}
ROWS=${DEMO_ROWS:-}
if [ -z "$COLS" ]; then
  read -r ROWS COLS < <(stty size 2>/dev/null || echo "50 200")
fi

tm new-session -d -s demo -x "$COLS" -y "$ROWS" -c "$P" \
  "env -i HOME='$H' XDG_CONFIG_HOME='$H/.config' XDG_DATA_HOME='$H/.local/share' \
   XDG_STATE_HOME='$H/.local/state' XDG_CACHE_HOME='$H/.cache' \
   PATH='$RUN/bin:/usr/bin:/bin' SHELL=/usr/bin/zsh USER=demo \
   TERM=\"\$TERM\" COLORTERM=truecolor LANG=C.UTF-8 '$BIN'"
tm set -g status off
tm set -g prefix None
tm set -g prefix2 None
tm set -g escape-time 10
tm set -g mouse on
tm set -g set-clipboard on
tm set -g focus-events on
tm set -g default-terminal tmux-256color
tm set -ga terminal-overrides ",*:Tc"

screen() { tm capture-pane -p -t demo 2>/dev/null || true; }
# Waits up to 20 s for `$1` on screen.
want() {
  for _ in $(seq 100); do
    screen | grep -qE -- "$1" && return 0
    sleep 0.2
  done
  echo "demo setup: did not see '$1'. The screen was:" >&2
  screen >&2
  exit 1
}
key() { tm send-keys -t demo "$@"; sleep 0.5; }
prefix() { key C-Space; key "$@"; }
board() { prefix B; want 'Supervise'; }

echo "Preparing the demo, about half a minute..."
want 'demo shop %'

# Two agents started by hand, each in its own tab.
for agent in claude gemini; do
  prefix t
  key n
  want 'demo shop %'
  key -l "$agent"
  key Enter
  want "stand-in $agent"
done
prefix b
key 1

# Three agents launched from tasks, each a lazarobox chat in its own worktree.
launch() {
  board
  key "$1"
  key a
  key Enter
  want 'y creates|y/n|\(y\)|y makes|y starts'
  sleep 1
  key y
  sleep 2
  key Enter
  sleep 2
  key Enter
  sleep 1.5
}
launch 3
launch 2
launch 1
# Close the board and open it again, so no chat is left beside it.
board
key Escape
key Escape
prefix b
key 1
board
# Task #2 is the one that waits: select it, so its card shows the question.
key 2
want 'waiting'

if [ -n "${DEMO_DETACHED:-}" ]; then
  echo "ready: tmux -S $SOCK attach"
  while tm has-session -t demo 2>/dev/null; do sleep 2; done
else
  cat <<'TXT'
Ready: the task board opens in a moment, with task #2 selected and waiting for you.
Keys: Tab tiles · Enter open · y/n answer #2 · Ctrl+Space then B board again
To leave: Esc Esc closes the board, then Ctrl+Space q, y (or just close this terminal).
TXT
  sleep 3
  env -u TMUX tmux -S "$SOCK" attach -t demo || true
fi
