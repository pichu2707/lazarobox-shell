#!/bin/sh
# A second, private Ollama server for the demo, on 127.0.0.1:11500, that serves
# the models already installed for the system server (read only: no pull, no
# prune) and answers 3 requests at once, so three agents stream side by side.
# The system server answers one at a time (OLLAMA_NUM_PARALLEL=1); its own
# copy of the model should be stopped first (`ollama stop <model>`) so only one
# copy is loaded. Its keys and logs go to the demo HOME, never the real one.
B="$HOME/.cache/lazarobox-board-demo"
mkdir -p "$B/ollama-home"
export HOME="$B/ollama-home"
export OLLAMA_HOST=127.0.0.1:11500
export OLLAMA_MODELS="${OLLAMA_MODELS:-/usr/share/ollama/.ollama/models}"
export OLLAMA_NUM_PARALLEL=3
export OLLAMA_MAX_LOADED_MODELS=1
export OLLAMA_NOPRUNE=1
export OLLAMA_KEEP_ALIVE=10m
exec ollama serve >"$B/ollama.log" 2>&1
