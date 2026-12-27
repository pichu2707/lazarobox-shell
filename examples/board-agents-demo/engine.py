#!/usr/bin/env python3
"""DEMO ONLY: a scripted, Ollama-compatible stand-in engine. No model, no GPU.

Listens on 127.0.0.1, on a free port written to the file given as argument.
The task title in the chat's first message picks the script:
- search   : keeps working (streams text, reads and writes files) ~20 minutes
- rounding : asks to run `node --test` and waits for your y or n
- cart     : reads a file, answers and finishes
"""

import json
import os
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MODEL = "standin-coder:7b"
ROUNDS = 22
PAUSE = float(os.environ.get("DEMO_PAUSE", "3.5"))

NOTE = "(stand-in engine: scripted text, no real model)\n\n"

STEPS = [
    ("read_file", "src/products.js", None),
    ("read_file", "src/search.js", None),
    ("write_file", "src/search.js",
     "export const search = (list, q) =>\n  list.filter((p) => p.name.toLowerCase().includes(q.toLowerCase()));\n"),
    ("read_file", "test/search.test.js", None),
    ("write_file", "test/search.test.js",
     "import { test } from \"node:test\";\nimport { search } from \"../src/search.js\";\n\ntest(\"matches by name\", () => search([{ name: \"Mug\" }], \"mu\"));\n"),
    ("read_file", "src/cart.js", None),
]

LINES = [
    "Reading {f} to see how the list is built.",
    "The filter runs on every key press; adding a small debounce.",
    "Editing {f}: match the name without case.",
    "Running tests (simulated): 12 passed, 0 failed.",
    "Checking the empty query: it must return the whole list.",
    "Looking at the callers of search() in {f}.",
    "Running tests (simulated): 14 passed, 0 failed.",
    "Tidying the result count under the search box.",
]


def chunk(msg, done=False, **extra):
    return {"model": MODEL, "message": msg, "done": done, **extra}


def say(text):
    return chunk({"role": "assistant", "content": text})


def tool(name, **args):
    return chunk({"role": "assistant", "content": "",
                  "tool_calls": [{"function": {"name": name, "arguments": args}}]})


def words(text, pause=0.05):
    for w in text.split(" "):
        yield say(w + " ")
        time.sleep(pause)


def reply(req):
    msgs = req.get("messages", [])
    users = [str(m.get("content", "")) for m in msgs if m.get("role") == "user"]
    first = users[0].lower() if users else ""
    last = max((i for i, m in enumerate(msgs) if m.get("role") == "user"), default=-1)
    done = sum(1 for m in msgs[last + 1:] if m.get("role") == "tool")
    if not req.get("tools"):
        yield from words("Demo task. " + NOTE)
    elif len(users) > 1:
        yield from words("Noted. " + NOTE + "That is all for this demo task.")
    elif "search" in first:
        if done == 0:
            yield from words(NOTE + "Plan: read the list, add the search, then run the tests.\n\n")
        if done >= ROUNDS:
            yield from words("Search is in place. " + NOTE)
            return
        name, path, content = STEPS[done % len(STEPS)]
        for k in range(12):
            line = LINES[(done * 3 + k) % len(LINES)].format(f=path)
            yield from words(f"- {line}\n")
            time.sleep(PAUSE)
        if content is None:
            yield tool(name, path=path)
        else:
            yield tool(name, path=path, content=content + f"// pass {done}\n")
    elif "rounding" in first:
        if done == 0:
            yield from words(NOTE + "Reading the total before touching it.\n")
            yield tool("read_file", path="src/cart.js")
        elif done == 1:
            yield from words("The total adds floats. I want to run the tests first.\n")
            time.sleep(6)
            yield tool("run_in_pane", command="node --test")
        else:
            yield from words("Command answered. " + NOTE + "That is all for this demo task.")
    else:
        if done == 0:
            yield from words(NOTE + "Reading the cart to cover it with tests.\n")
            yield tool("read_file", path="src/cart.js")
        else:
            yield from words("Writing the three cases.\n")
            # Long enough for the script to leave this chat, so it ends unseen.
            time.sleep(14)
            yield from words("Done: the cart total has tests for an empty cart, one item and two items.\n"
                             "Running tests (simulated): 3 passed, 0 failed.")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, obj):
        body = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/api/tags"):
            self.send({"models": [{"name": MODEL, "model": MODEL, "size": 1000, "digest": "standin",
                                   "details": {"parameter_size": "7B", "family": "standin"}}]})
        elif self.path.startswith("/api/version"):
            self.send({"version": "0.30.10"})
        else:
            self.send({"models": []})

    def do_POST(self):
        size = int(self.headers.get("Content-Length", 0))
        req = json.loads(self.rfile.read(size) or b"{}")
        if self.path.startswith("/api/show"):
            self.send({"capabilities": ["completion", "tools"], "details": {"parameter_size": "7B"},
                       "model_info": {"general.architecture": "standin", "standin.context_length": 131072}})
            return
        if not self.path.startswith("/api/chat"):
            self.send({})
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/x-ndjson")
        self.end_headers()
        try:
            stream = reply(req)
            if req.get("stream") is False:
                stream = list(stream)
                msg = {"role": "assistant",
                       "content": "".join(c["message"]["content"] for c in stream)}
                self.wfile.write(json.dumps(chunk(msg, True, done_reason="stop")).encode())
                return
            for part in stream:
                self.wfile.write((json.dumps(part) + "\n").encode())
                self.wfile.flush()
            size = len(json.dumps(req)) // 4
            end = chunk({"role": "assistant", "content": ""}, True, done_reason="stop",
                        prompt_eval_count=size, eval_count=180)
            self.wfile.write((json.dumps(end) + "\n").encode())
        except (BrokenPipeError, ConnectionResetError):
            pass


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
server.daemon_threads = True
with open(sys.argv[1], "w") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
