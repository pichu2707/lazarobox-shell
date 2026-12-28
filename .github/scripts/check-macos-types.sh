#!/usr/bin/env bash
# Lints the crate for macOS from Linux, tests included, with no Mac.
#
# macOS runs once a night and before a release (macos.yml), so code that only
# builds on Linux would reach main unseen. Clippy needs no linker and no Apple
# SDK. The C sources of the dependencies (SQLite) are not compiled: a stand-in
# writes empty objects, which only a link would miss.
set -euo pipefail

target=aarch64-apple-darwin
tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT

cat >"$tools/cc" <<'EOF'
#!/bin/sh
out=
while [ $# -gt 0 ]; do
  if [ "$1" = -o ]; then out=$2; shift; fi
  shift
done
if [ -n "$out" ]; then : >"$out"; fi
EOF
cat >"$tools/ar" <<'EOF'
#!/bin/sh
for arg in "$@"; do
  case $arg in *.a) : >"$arg" ;; esac
done
EOF
chmod +x "$tools/cc" "$tools/ar"

export CC_aarch64_apple_darwin="$tools/cc"
export CXX_aarch64_apple_darwin="$tools/cc"
export AR_aarch64_apple_darwin="$tools/ar"
cargo clippy --locked --target "$target" --all-targets -- -D warnings
