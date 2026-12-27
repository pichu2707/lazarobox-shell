# Demo: agents on the task board (#493)

Test branch only, not meant to be merged. It shows agents started by hand in
terminal panes next to those launched from tasks. No account, model or GPU.

Needs Linux with `tmux`, `node`, `python3`, `git`, `zsh` and a Rust toolchain.

```sh
git clone -b test/board-agents-demo https://github.com/pichu2707/lazarobox-shell
cd lazarobox-shell
cargo build --release
./examples/board-agents-demo/demo.sh
```

It uses a temporary home, so your own configuration is not touched, and removes
everything it started when you leave.
