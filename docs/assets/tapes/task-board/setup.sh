#!/bin/sh
# Rebuilds the isolated demo for docs/assets/tapes/task-board.tape from
# scratch, under ~/.cache/lazarobox-board-demo only: a HOME of its own (config,
# data and state), the fictional git repository ~/neon inside it,
# and a config.toml whose only engine is a LOCAL Ollama model already
# installed, served by ollama.sh on 127.0.0.1:11500 (no cloud engine, no
# account, no download). It never reads or
# writes the real ~/.config/lazarobox or ~/.local/share/lazarobox. The repo
# sits at ~/neon so the task worktrees beside it get short paths, which keeps
# an approval short enough to be shown whole, and answered, in its tile.
set -eu
B="$HOME/.cache/lazarobox-board-demo"
H="$B/home"
MODEL="${LZR_DEMO_MODEL:-qwen3:1.7b}"
case "$H" in /tmp/*) echo "refusing a demo HOME under /tmp" >&2; exit 1 ;; esac

# Fresh state on every render: the old home, the repo and its task worktrees.
rm -rf "$H"
mkdir -p "$H/.config/lazarobox" "$H/.local/share" "$H/.local/state" "$H/.cache"
chmod 700 "$H/.config/lazarobox"

cat > "$H/.config/lazarobox/config.toml" <<TOML
# Isolated demo config: one local Ollama model, nothing in the cloud.
[ai]
engine = "ollama"
model = "$MODEL"
local_only = true

[ai.tasks.chat]
engine = "ollama"
model = "$MODEL"

# The private server of ollama.sh, which answers three agents at once.
[ai.servers.ollama]
port = 11500
keep_alive = "10m"
num_ctx_cap = 4096

[ai.memory]
enabled = false

[ai.tools]
enabled = true
approval = "ask"

[updates]
check = false
TOML

# A quiet zsh with a short prompt (no new-user wizard).
mkdir -p "$H/.zsh"
cat > "$H/.zshenv" <<'ZSH'
export ZDOTDIR="$HOME/.zsh"
ZSH
cat > "$H/.zsh/.zshrc" <<'ZSH'
HISTFILE="$HOME/.zsh/history"
PROMPT='%F{cyan}%~%f $ '
ZSH

# The fictional project: a tiny neon arcade web app.
R="$H/neon"
mkdir -p "$R/src" "$R/test"
cat > "$R/README.md" <<'TXT'
# neon

A tiny browser arcade with a neon high-score board.
TXT
cat > "$R/index.html" <<'TXT'
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>neon</title>
  <link rel="stylesheet" href="style.css">
</head>
<body>
  <h1 class="glow">NEON ARCADE</h1>
  <canvas id="game" width="480" height="320"></canvas>
  <script type="module" src="src/game.js"></script>
</body>
</html>
TXT
cat > "$R/style.css" <<'TXT'
body { background: #0b0f14; color: #e6f7ff; font-family: monospace; }
.glow { color: #ff2bd6; text-shadow: 0 0 8px #ff2bd6, 0 0 24px #00e5ff; }
canvas { border: 2px solid #00e5ff; }
TXT
cat > "$R/src/scores.js" <<'TXT'
// Parses "name:points" lines into a sorted high-score list.
export function parseScores(text) {
  return text
    .split("\n")
    .map((line) => line.split(":"))
    .map(([name, points]) => ({ name, points: Number(points) }))
    .sort((a, b) => b.points - a.points);
}
TXT
cat > "$R/src/game.js" <<'TXT'
import { parseScores } from "./scores.js";

const canvas = document.getElementById("game");
const ctx = canvas.getContext("2d");
ctx.fillStyle = "#00e5ff";
ctx.fillText("PRESS START", 200, 160);
console.log(parseScores("ada:900\nlin:750"));
TXT
cat > "$R/test/scores.test.js" <<'TXT'
import { test } from "node:test";
import assert from "node:assert";
import { parseScores } from "../src/scores.js";

test("sorts by points", () => {
  const list = parseScores("lin:750\nada:900");
  assert.equal(list[0].name, "ada");
});
TXT
git -C "$R" init -q -b main
git -C "$R" config user.name "Neon Demo"
git -C "$R" config user.email "demo@neon-arcade.example"
git -C "$R" add -A
git -C "$R" commit -q -m "feat: neon arcade skeleton"
# Five tasks already on the board; the tape creates the sixth with `n`.
NOW=$(date +%s)
mkdir -p "$R/.lzr"
task() { printf '    {"created": %s, "id": %s, "launches": [], "note": "", "state": "todo",\n     "title": "%s", "updated": %s}' "$NOW" "$1" "$2" "$NOW"; }
{
  printf '{\n  "next_id": 6,\n  "rev": 5,\n  "tasks": [\n'
  task 1 "High-score table"; printf ',\n'
  task 2 "Fix the title glow"; printf ',\n'
  task 3 "Explain the score parser"; printf ',\n'
  task 4 "Start screen"; printf ',\n'
  task 5 "Better README intro"; printf '\n'
  printf '  ],\n  "version": 1\n}\n'
} > "$R/.lzr/tasks.json"
echo "demo ready: $R (model $MODEL)"
