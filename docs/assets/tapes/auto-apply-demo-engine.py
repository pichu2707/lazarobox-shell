#!/usr/bin/env python3
"""DEMO ONLY: a scripted, Ollama-compatible engine for run-auto-apply.tape.

It listens on 127.0.0.1:<port> (default 11555) and answers lazarobox's Ollama
requests deterministically, with no model, network or key. For the demo
prompts it replies with tool calls: write_file for the file the prompt names
(notes, todo or changelog), then propose_batch, then a short text. Any other
prompt gets a plain text reply.

Usage: python3 -I auto-apply-demo-engine.py [port]
"""

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 11555

# keyword in the prompt -> (path, content)
FILES = {
    "notes": ("notes.md", "# Notes\n\n- Ship the auto-apply demo.\n- Review the README.\n"),
    "todo": ("todo.md", "# Todo\n\n- [ ] Tag the release.\n- [ ] Update the changelog.\n"),
    "changelog": ("changelog.md", "# Changelog\n\n## Unreleased\n\n- Added the demo files.\n"),
}


def call(name, **args):
    return {"role": "assistant", "content": "",
            "tool_calls": [{"function": {"name": name, "arguments": args}}]}


def text(t):
    return {"role": "assistant", "content": t}


def brain(req):
    msgs = req["messages"]
    last_user = max((i for i, m in enumerate(msgs) if m.get("role") == "user"), default=-1)
    prompt = str(msgs[last_user].get("content", "")).lower() if last_user >= 0 else ""
    made = [c["function"]["name"] for m in msgs[last_user + 1:] for c in m.get("tool_calls") or []]
    names = {t["function"]["name"] for t in req.get("tools") or []}
    entry = next((v for k, v in FILES.items() if k in prompt), None)
    if entry is None or "write_file" not in names:
        return text("This demo engine only writes notes, todo or changelog files.")
    if "write_file" not in made:
        return call("write_file", path=entry[0], content=entry[1])
    if "propose_batch" not in made:
        return call("propose_batch")
    return text("Proposed " + entry[0] + ".")


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, obj, nd=False):
        body = (json.dumps(obj) + ("\n" if nd else "")).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/x-ndjson" if nd else "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.startswith("/api/tags"):
            self.send({"models": [{"name": "demo:7b", "model": "demo:7b", "size": 1000,
                                   "digest": "demo",
                                   "details": {"parameter_size": "7B", "family": "demo"}}]})
        elif self.path.startswith("/api/version"):
            self.send({"version": "0.30.10"})
        else:
            self.send({"models": []})

    def do_POST(self):
        size = int(self.headers.get("Content-Length", 0))
        req = json.loads(self.rfile.read(size) or b"{}")
        if self.path.startswith("/api/show"):
            self.send({"capabilities": ["completion", "tools"],
                       "details": {"parameter_size": "7B"},
                       "model_info": {"general.architecture": "demo",
                                      "demo.context_length": 32768}})
        elif self.path.startswith("/api/chat"):
            self.send({"model": "demo:7b", "message": brain(req), "done": True,
                       "done_reason": "stop", "prompt_eval_count": 100, "eval_count": 20},
                      nd=True)
        else:
            self.send({"error": "not found"})


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
