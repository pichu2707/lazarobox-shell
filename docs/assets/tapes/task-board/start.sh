#!/bin/sh
# Starts the installed lazarobox in the isolated demo HOME made by setup.sh,
# in the fictional repository. Nothing points at the real config or data.
B="$HOME/.cache/lazarobox-board-demo"
H="$B/home"
BIN="${LZR_DEMO_BIN:-$HOME/.cargo/bin/lazarobox-shell}"
unset LAZAROBOX TMUX
export HOME="$H"
export XDG_CONFIG_HOME="$H/.config"
export XDG_DATA_HOME="$H/.local/share"
export XDG_STATE_HOME="$H/.local/state"
export XDG_CACHE_HOME="$H/.cache"
export ZDOTDIR="$H/.zsh"
export SHELL=/usr/bin/zsh
export LANG=C.UTF-8
cd "$H/neon" || exit 1
exec "$BIN"
