#!/usr/bin/env bash
# Tests for clean-builds.sh. Needs no network: every case builds a small
# repository with worktrees in a scratch directory and runs the script there.
# Usage: scripts/tests/clean-builds-test.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/../clean-builds.sh"

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

pass=0
fail=0
check() { # check <name> <condition exit status>
  if [ "$2" -eq 0 ]; then
    pass=$((pass + 1))
    echo "ok   - $1"
  else
    fail=$((fail + 1))
    echo "FAIL - $1"
  fi
}

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

# commit <dir> <file> <unix time>
commit() {
  echo "$2" > "$1/$2"
  git -C "$1" add "$2"
  GIT_AUTHOR_DATE="@$3 +0000" GIT_COMMITTER_DATE="@$3 +0000" \
    git -C "$1" commit -q -m "add $2"
}

# worktree <name> <unix time> <merged: 1/0>: a worktree on branch <name> with
# one commit at that time and a 256 KiB build folder.
worktree() {
  local dir="$scratch/wt/$1"
  git -C "$repo" worktree add -q -b "$1" "$dir" main
  commit "$dir" "$1.txt" "$2"
  mkdir -p "$dir/target/debug"
  head -c 262144 /dev/zero > "$dir/target/debug/blob"
  if [ "$3" = 1 ]; then
    git -C "$repo" merge -q --no-ff -m "merge $1" "$1"
  fi
}

# fixture: the main checkout on main and five worktrees.
fixture() {
  rm -rf "$scratch/repo" "$scratch/wt"
  repo="$scratch/repo"
  mkdir -p "$repo" "$scratch/wt"
  git -C "$repo" init -q -b main
  printf 'target/\ntarget-*/\n' > "$repo/.gitignore"
  git -C "$repo" add .gitignore
  commit "$repo" README 1000000000
  worktree old 1000000100 1
  worktree new 1000000200 1
  worktree dirty 1000000300 1
  echo wip > "$scratch/wt/dirty/wip.txt"
  worktree unmerged 1000000400 0
  worktree locked 1000000050 1
  git -C "$repo" worktree lock "$scratch/wt/locked"
}

# run <args...>: runs the script from the main checkout; sets out and code.
run() {
  code=0
  out="$(cd "$repo" && "$script" --base main "$@" 2>&1)" || code=$?
}

kib() { du -sk "$1" | awk '{ print $1 }'; }

# total_kib: what the script adds up, the main checkout and every worktree.
total_kib() {
  local sum=0 d
  for d in "$repo" "$scratch"/wt/*; do sum=$((sum + $(kib "$d"))); done
  echo "$sum"
}

has_branch() { git -C "$repo" rev-parse --verify --quiet "refs/heads/$1" > /dev/null; }

# Listing only: every state named, nothing removed.
fixture
run --cap 0K
check "a dry run exits 0" "$([ "$code" = 0 ]; echo $?)"
for state in main merged dirty unmerged locked; do
  check "the listing names the $state state" "$(grep -q " $state " <<< "$out"; echo $?)"
done
check "a build folder says it costs only a rebuild" \
  "$(grep -q 'compiler output only: removing it costs a rebuild' <<< "$out"; echo $?)"
check "a dirty worktree says why it is kept" "$(grep -q 'uncommitted changes: not removed' <<< "$out"; echo $?)"
check "an unmerged worktree says why it is kept" "$(grep -q 'commits not in main: not removed' <<< "$out"; echo $?)"
check "a dry run names what it would remove, oldest first" \
  "$(grep 'would remove' <<< "$out" | head -n 1 | grep -q '/wt/old '; echo $?)"
check "a dry run removes nothing" "$([ -d "$scratch/wt/old" ] && [ -d "$scratch/wt/new" ]; echo $?)"

# Under the cap: nothing to do, even with --apply.
fixture
run --apply --cap 100G
check "under the cap removes nothing" \
  "$(grep -q 'under the cap: nothing to remove' <<< "$out" && [ -d "$scratch/wt/old" ]; echo $?)"

# Just over the cap: only the oldest merged worktree goes, with its branch.
fixture
cap=$(($(total_kib) - 1))
run --apply --cap "${cap}K"
check "--apply exits 0" "$([ "$code" = 0 ]; echo $?)"
check "the oldest merged worktree is removed" "$([ ! -e "$scratch/wt/old" ]; echo $?)"
check "its branch is deleted" "$(! has_branch old; echo $?)"
check "a newer merged worktree is kept once under the cap" "$([ -d "$scratch/wt/new" ] && has_branch new; echo $?)"
check "git no longer lists the removed worktree" \
  "$(! git -C "$repo" worktree list | grep -q '/wt/old '; echo $?)"

# A cap of zero: every merged clean worktree goes, nothing else.
fixture
run --apply --cap 0K
check "every merged clean worktree is removed" "$([ ! -e "$scratch/wt/old" ] && [ ! -e "$scratch/wt/new" ]; echo $?)"
check "a dirty worktree is kept with its work" "$([ -f "$scratch/wt/dirty/wip.txt" ]; echo $?)"
check "an unmerged worktree and its branch are kept" "$([ -d "$scratch/wt/unmerged" ] && has_branch unmerged; echo $?)"
check "a locked worktree is kept" "$([ -d "$scratch/wt/locked" ]; echo $?)"
check "the main checkout and its build folder are kept" "$([ -d "$repo/.git" ]; echo $?)"

# Run from a merged worktree: that one is not removed.
fixture
code=0
out="$(cd "$scratch/wt/new" && "$script" --base main --apply --cap 0K 2>&1)" || code=$?
check "the worktree the script runs from is kept" \
  "$([ "$code" = 0 ] && [ -d "$scratch/wt/new" ] && grep -q ' current ' <<< "$out"; echo $?)"

# Untracked files count as work even when the user's config hides them.
fixture
git -C "$repo" config status.showUntrackedFiles no
echo notes > "$scratch/wt/old/notes.txt"
run --apply --cap 0K
check "untracked files keep a worktree with status.showUntrackedFiles=no" \
  "$([ -f "$scratch/wt/old/notes.txt" ] && grep -q 'uncommitted changes' <<< "$out"; echo $?)"

# The base's own branch, checked out in a worktree, is never "merged" into
# itself: neither the worktree nor the branch goes.
fixture
git -C "$repo" checkout -q -b side
git -C "$repo" worktree add -q "$scratch/wt/base" main
commit "$scratch/wt/base" only-here.txt 1000000500
run --apply --cap 0K
check "the worktree of the base branch is kept" "$([ -f "$scratch/wt/base/only-here.txt" ]; echo $?)"
check "the base branch is not deleted" "$(has_branch main; echo $?)"

# A binary running from inside a worktree's build folder keeps that worktree:
# deleting it would pull the executable from under the process.
fixture
worktree busy 1000000010 1
mkdir -p "$scratch/wt/busy/target/release"
cp "$(command -v sleep)" "$scratch/wt/busy/target/release/sleep"
"$scratch/wt/busy/target/release/sleep" 300 &
busy_pid=$!
sleep 0.3
run --apply --cap 0K
kill "$busy_pid" 2> /dev/null || true
wait "$busy_pid" 2> /dev/null || true
check "a worktree with a running build binary is kept" "$([ -d "$scratch/wt/busy" ] && has_branch busy; echo $?)"
check "it says a running process is the reason" \
  "$(grep -q 'running process: not removed' <<< "$out"; echo $?)"
check "it names the running binary" "$(grep -q 'target/release/sleep' <<< "$out"; echo $?)"
check "other merged worktrees are still removed" "$([ ! -e "$scratch/wt/old" ]; echo $?)"
check "--apply says it never removes build folders on their own" \
  "$(grep -q 'never removes a build folder on its own' <<< "$out"; echo $?)"

# Once the process is gone the same worktree is removable.
run --apply --cap 0K
check "a worktree is removed once its binary stopped" "$([ ! -e "$scratch/wt/busy" ]; echo $?)"

# A worktree registered through a symlinked path is still found: /proc shows
# the real path of the binary.
fixture
mkdir -p "$scratch/real"
ln -s "$scratch/real" "$scratch/link"
git -C "$repo" worktree add -q -b linked "$scratch/link/linked" main
commit "$scratch/link/linked" linked.txt 1000000020
git -C "$repo" merge -q --no-ff -m "merge linked" linked
mkdir -p "$scratch/link/linked/target/release"
cp "$(command -v sleep)" "$scratch/link/linked/target/release/sleep"
"$scratch/link/linked/target/release/sleep" 300 &
link_pid=$!
sleep 0.3
run --apply --cap 0K
kill "$link_pid" 2> /dev/null || true
wait "$link_pid" 2> /dev/null || true
check "a symlinked worktree path with a running binary is kept" \
  "$([ -d "$scratch/real/linked" ] && has_branch linked; echo $?)"
git -C "$repo" worktree remove --force "$scratch/link/linked" 2> /dev/null || true

# Another user's process cannot be read: the listing says so (Linux, non-root).
if [ -d /proc/1 ] && [ "$(id -u)" != 0 ] && ! readlink /proc/1/exe > /dev/null 2>&1; then
  fixture
  run --cap 0K
  check "unreadable processes are reported" \
    "$(grep -q 'some processes could not be read: a binary they run is not detected' <<< "$out"; echo $?)"
fi

# --- stale incremental cache -------------------------------------------------

# touch_ago <days> <path>: sets the mtime <days> days back (GNU, then BSD).
touch_ago() {
  touch -d "$1 days ago" "$2" 2> /dev/null || touch -t "$(date -v-"$1"d +%Y%m%d%H%M)" "$2"
}

# mk_incr <target> <profile> <name> <age in days>: a 64 KiB incremental dir.
mk_incr() {
  local d="$1/$2/incremental/$3"
  mkdir -p "$d"
  head -c 65536 /dev/zero > "$d/data"
  touch_ago "$4" "$d/data"
  touch_ago "$4" "$d"
}

# incr_fixture: the main checkout's target/ with stale and fresh incremental
# dirs in three profiles, plus things that are never pruned.
incr_fixture() {
  fixture
  local t="$repo/target"
  mk_incr "$t" debug old_a-1 10
  mk_incr "$t" debug old_b-2 5
  mk_incr "$t" debug fresh-3 0
  mk_incr "$t" release rel_old-4 7
  mk_incr "$t" fast c_old-5 9
  mkdir -p "$t/debug/deps" "$t/debug/build/x"
  head -c 65536 /dev/zero > "$t/debug/deps/lib.rlib"
  head -c 65536 /dev/zero > "$t/debug/binary"
  head -c 1024 /dev/zero > "$t/debug/incremental/stray-file"
  for p in debug/deps debug/build/x debug/binary debug/incremental/stray-file debug/deps/lib.rlib; do
    touch_ago 10 "$t/$p"
  done
}

t="$scratch/repo/target"
incr_fixture
run --cap 100G
check "the listing counts stale incremental dirs per build folder" \
  "$(grep -q 'stale incremental cache: 4 dir(s)' <<< "$out"; echo $?)"
check "the listing names the stale dirs, any profile" \
  "$(grep -q 'debug/incremental/old_a-1' <<< "$out" && grep -q 'release/incremental/rel_old-4' <<< "$out" \
    && grep -q 'fast/incremental/c_old-5' <<< "$out"; echo $?)"
check "the listing does not name a fresh dir" "$(! grep -q 'fresh-3' <<< "$out"; echo $?)"
check "the listing says pruning is independent of the cap" \
  "$(grep -q 'independent of --cap' <<< "$out"; echo $?)"
check "listing only removes no incremental dir" \
  "$([ -d "$t/debug/incremental/old_a-1" ] && [ -d "$t/fast/incremental/c_old-5" ]; echo $?)"
check "the listing counts the default age of 3 days" "$(grep -q 'older than 3 days' <<< "$out"; echo $?)"

incr_fixture
run --apply --cap 100G
check "--apply under the cap exits 0" "$([ "$code" = 0 ]; echo $?)"
check "--apply removes the stale incremental dirs in every profile" \
  "$([ ! -e "$t/debug/incremental/old_a-1" ] && [ ! -e "$t/debug/incremental/old_b-2" ] \
    && [ ! -e "$t/release/incremental/rel_old-4" ] && [ ! -e "$t/fast/incremental/c_old-5" ]; echo $?)"
check "--apply keeps a fresh incremental dir" "$([ -d "$t/debug/incremental/fresh-3" ]; echo $?)"
check "--apply keeps deps/, build/ and the binary, whatever their age" \
  "$([ -f "$t/debug/deps/lib.rlib" ] && [ -d "$t/debug/build/x" ] && [ -f "$t/debug/binary" ]; echo $?)"
check "--apply keeps the incremental folders and loose files in them" \
  "$([ -f "$t/debug/incremental/stray-file" ] && [ -d "$t/release/incremental" ]; echo $?)"
check "--apply keeps worktrees under the cap" "$([ -d "$scratch/wt/old" ]; echo $?)"
check "--apply reports what it pruned" "$(grep -q 'pruned 4 stale incremental dir(s)' <<< "$out"; echo $?)"

incr_fixture
run --apply --cap 100G --incremental-age 6
check "--incremental-age 6 removes only dirs older than 6 days" \
  "$([ ! -e "$t/debug/incremental/old_a-1" ] && [ ! -e "$t/release/incremental/rel_old-4" ] \
    && [ ! -e "$t/fast/incremental/c_old-5" ] && [ -d "$t/debug/incremental/old_b-2" ]; echo $?)"
incr_fixture
run --apply --cap 100G --incremental-age 30
check "--incremental-age 30 removes nothing" \
  "$([ -d "$t/debug/incremental/old_a-1" ] && ! grep -q 'stale incremental cache' <<< "$out"; echo $?)"

# A stale dir in a worktree's build folder and in a stray target-* is listed
# and pruned too.
incr_fixture
mk_incr "$scratch/wt/dirty/target" debug wt_old-6 8
mk_incr "$scratch/wt/dirty/target-alt" debug alt_old-7 8
run --apply --cap 100G
check "worktree build folders and target-* are pruned" \
  "$([ ! -e "$scratch/wt/dirty/target/debug/incremental/wt_old-6" ] \
    && [ ! -e "$scratch/wt/dirty/target-alt/debug/incremental/alt_old-7" ]; echo $?)"
check "pruning a dirty worktree's build cache keeps its work" "$([ -f "$scratch/wt/dirty/wip.txt" ]; echo $?)"

# A binary running from inside the build folder skips it.
incr_fixture
mkdir -p "$t/release"
cp "$(command -v sleep)" "$t/release/sleep"
"$t/release/sleep" 300 &
pid_a=$!
sleep 0.3
run --apply --cap 100G
kill "$pid_a" 2> /dev/null || true
wait "$pid_a" 2> /dev/null || true
check "a running binary skips pruning of that build folder" \
  "$([ -d "$t/debug/incremental/old_a-1" ] && grep -q 'skipped .*target: running process' <<< "$out"; echo $?)"
check "the skip names the running binary" "$(grep -q 'release/sleep' <<< "$out"; echo $?)"

# Linux only: a held .cargo-lock and a cargo/rustc process in the worktree.
if [ -r /proc/self/exe ]; then
  incr_fixture
  mkdir -p "$t/debug"
  (exec 9> "$t/debug/.cargo-lock"; exec sleep 300) &
  pid_b=$!
  sleep 0.3
  run --apply --cap 100G
  kill "$pid_b" 2> /dev/null || true
  wait "$pid_b" 2> /dev/null || true
  check "a held .cargo-lock skips pruning with a message" \
    "$([ -d "$t/debug/incremental/old_a-1" ] && grep -q 'skipped .*target: cargo is building here' <<< "$out"; echo $?)"

  incr_fixture
  mkdir -p "$scratch/bin"
  cp "$(command -v sleep)" "$scratch/bin/rustc"
  (cd "$repo/src-dir" 2> /dev/null || { mkdir -p "$repo/src-dir" && cd "$repo/src-dir"; }; exec "$scratch/bin/rustc" 300) &
  pid_c=$!
  sleep 0.3
  run --apply --cap 100G
  kill "$pid_c" 2> /dev/null || true
  wait "$pid_c" 2> /dev/null || true
  check "a rustc running in the worktree skips pruning with a message" \
    "$([ -d "$t/debug/incremental/old_a-1" ] && grep -q 'cargo is building here' <<< "$out"; echo $?)"
  # A building process elsewhere does not block pruning.
  incr_fixture
  (cd "$scratch" && exec "$scratch/bin/rustc" 300) &
  pid_d=$!
  sleep 0.3
  run --apply --cap 100G
  kill "$pid_d" 2> /dev/null || true
  wait "$pid_d" 2> /dev/null || true
  check "a rustc in another folder does not block pruning" "$([ ! -e "$t/debug/incremental/old_a-1" ]; echo $?)"
fi

# Symlinks: pruning never follows one out of the build folder.
out_incr() { # out_incr <dir> <name>: an aged incremental entry outside the build folder
  rm -rf "$1"
  mk_incr "$1" . "$2" 10
}
incr_fixture
out_incr "$scratch/outside" out_old-9
rm -rf "$t/release"
ln -s "$scratch/outside" "$t/release"
run --apply --cap 100G
check "a symlinked profile dir is not pruned through" \
  "$([ -d "$scratch/outside/incremental/out_old-9" ]; echo $?)"
check "a symlinked profile dir is reported" "$(grep -q 'skipped .*release: symlink' <<< "$out"; echo $?)"
check "real profiles are still pruned next to a symlinked one" "$([ ! -e "$t/debug/incremental/old_a-1" ]; echo $?)"

incr_fixture
out_incr "$scratch/outside" out_old-9
rm -rf "$t/fast/incremental"
ln -s "$scratch/outside/incremental" "$t/fast/incremental"
run --apply --cap 100G
check "a symlinked incremental dir is not pruned through" \
  "$([ -d "$scratch/outside/incremental/out_old-9" ]; echo $?)"
check "a symlinked incremental dir is reported" "$(grep -q 'skipped .*incremental: symlink' <<< "$out"; echo $?)"

incr_fixture
rm -rf "$scratch/outside"
mkdir -p "$scratch/outside"
mk_incr "$scratch/outside" debug out_old-9 10
rm -rf "$scratch/wt/dirty/target"
ln -s "$scratch/outside" "$scratch/wt/dirty/target"
run --apply --cap 100G
check "a symlinked build folder is not pruned through" \
  "$([ -d "$scratch/outside/debug/incremental/out_old-9" ]; echo $?)"
check "a symlinked build folder is reported" "$(grep -q 'skipped .*dirty/target: symlink' <<< "$out"; echo $?)"

# A symlinked triple dir in a cross-target layout is skipped too.
incr_fixture
out_incr "$scratch/outside" out_old-9
mkdir -p "$scratch/outside/debug"
mv "$scratch/outside/incremental" "$scratch/outside/debug/incremental"
ln -s "$scratch/outside" "$t/x86_64-unknown-linux-gnu"
run --apply --cap 100G
check "a symlinked target-triple dir is not pruned through" \
  "$([ -d "$scratch/outside/debug/incremental/out_old-9" ]; echo $?)"
check "a symlinked target-triple dir is reported" "$(grep -q 'skipped .*x86_64-unknown-linux-gnu: symlink' <<< "$out"; echo $?)"
rm -rf "$scratch/outside"

# Cross-target and flycheck layouts: any incremental dir 2 or 3 levels down.
incr_fixture
mk_incr "$t/aarch64-apple-darwin" debug cross_old-8 9
mk_incr "$t/aarch64-apple-darwin" debug cross_fresh-8 0
mk_incr "$t/flycheck0" debug fly_old-9 9
mk_incr "$t/a/b" c deep_old-1 9
run --cap 100G
check "the listing finds incremental dirs under a target triple and flycheck" \
  "$(grep -q 'aarch64-apple-darwin/debug/incremental/cross_old-8' <<< "$out" \
    && grep -q 'flycheck0/debug/incremental/fly_old-9' <<< "$out" && grep -q 'stale incremental cache: 6 dir(s)' <<< "$out"; echo $?)"
run --apply --cap 100G
check "--apply prunes a cross-target and a flycheck incremental dir" \
  "$([ ! -e "$t/aarch64-apple-darwin/debug/incremental/cross_old-8" ] && [ ! -e "$t/flycheck0/debug/incremental/fly_old-9" ]; echo $?)"
check "--apply keeps a fresh cross-target dir" "$([ -d "$t/aarch64-apple-darwin/debug/incremental/cross_fresh-8" ]; echo $?)"
check "an incremental dir deeper than 3 levels is not scanned" "$([ -d "$t/a/b/c/incremental/deep_old-1" ]; echo $?)"

# Names with a newline are one dir, not two.
incr_fixture
nl="nl"$'\n'"x-1"
if mk_incr "$t" debug "$nl" 10 2> /dev/null; then
  run --apply --cap 100G
  check "a stale dir with a newline in its name is pruned" "$([ ! -e "$t/debug/incremental/$nl" ]; echo $?)"
  check "the other stale dirs are pruned too" "$([ ! -e "$t/debug/incremental/old_a-1" ]; echo $?)"
fi

# The cap decision uses the total after pruning.
incr_fixture
cap=$(($(total_kib) - 100))
run --apply --cap "${cap}K"
check "pruning that brings the total under the cap keeps every worktree" \
  "$([ -d "$scratch/wt/old" ] && [ -d "$scratch/wt/new" ] && grep -q 'under the cap: nothing to remove' <<< "$out"; echo $?)"
check "the stale dirs were pruned in that run" "$([ ! -e "$t/debug/incremental/old_a-1" ]; echo $?)"
incr_fixture
run --cap "${cap}K"
check "a dry run does not count pruning it did not do" \
  "$(grep -q 'would remove .*/wt/old' <<< "$out"; echo $?)"

# --- stale test/bin artifacts in deps/ ---------------------------------------

# mk_dep <target> <profile> <name> <n> <age in days>: an executable
# <name>-<16 hex from n> of 64 KiB in <profile>/deps with its .d file.
mk_dep() {
  local d="$1/$2/deps" base
  base="$3-$(printf '%016x' "$4")"
  mkdir -p "$d"
  head -c 65536 /dev/zero > "$d/$base"
  chmod +x "$d/$base"
  echo "$base: src/main.rs" > "$d/$base.d"
  touch_ago "$5" "$d/$base"
  touch_ago "$5" "$d/$base.d"
}

dh() { printf '%s-%016x' "$1" "$2"; } # dh <name> <n>: the file name mk_dep makes

# deps_fixture: stale and fresh artifacts of two names, plus dependency
# libraries and loose files that are never pruned.
deps_fixture() {
  fixture
  local t="$repo/target"
  mk_dep "$t" debug app 1 20
  mk_dep "$t" debug app 2 10
  mk_dep "$t" debug app 3 0
  mk_dep "$t" debug other 4 30
  mk_dep "$t" debug other 5 15
  mk_dep "$t" debug lone 6 40
  mk_dep "$t" release app 7 12
  mk_dep "$t" release app 8 11
  head -c 65536 /dev/zero > "$t/debug/deps/libserde-00000000000000aa.rlib"
  head -c 1024 /dev/zero > "$t/debug/deps/libserde-00000000000000aa.rmeta"
  head -c 1024 /dev/zero > "$t/debug/deps/libmac-00000000000000bb.so"
  head -c 1024 /dev/zero > "$t/debug/deps/data-00000000000000cc"
  head -c 1024 /dev/zero > "$t/debug/deps/plain-file"
  chmod +x "$t/debug/deps/libmac-00000000000000bb.so"
  for f in libserde-00000000000000aa.rlib libserde-00000000000000aa.rmeta libmac-00000000000000bb.so \
    data-00000000000000cc plain-file; do
    touch_ago 50 "$t/debug/deps/$f"
  done
}

t="$scratch/repo/target"
deps_fixture
run --cap 100G
check "the listing counts stale test/bin artifacts per build folder" \
  "$(grep -q 'stale test/bin artifacts: 4 file(s)' <<< "$out"; echo $?)"
check "the listing names a stale artifact and says the newest is kept" \
  "$(grep -q "would remove .*debug/deps/$(dh app 1)" <<< "$out" && grep -q 'newest of each name kept' <<< "$out"; echo $?)"
check "the listing does not name the newest of a name" \
  "$(! grep -q "$(dh app 3)" <<< "$out" && ! grep -q "$(dh other 5)" <<< "$out" && ! grep -q "$(dh lone 6)" <<< "$out"; echo $?)"
check "the listing says deps pruning is independent of the cap" \
  "$(grep -q 'stale test/bin artifacts.*independent of --cap' <<< "$out"; echo $?)"
check "listing only removes no artifact" \
  "$([ -f "$t/debug/deps/$(dh app 1)" ] && [ -f "$t/debug/deps/$(dh app 1).d" ]; echo $?)"

deps_fixture
run --apply --cap 100G
check "--apply under the cap exits 0 (deps)" "$([ "$code" = 0 ]; echo $?)"
check "--apply removes stale artifacts and their .d files, any profile" \
  "$([ ! -e "$t/debug/deps/$(dh app 1)" ] && [ ! -e "$t/debug/deps/$(dh app 1).d" ] \
    && [ ! -e "$t/debug/deps/$(dh app 2)" ] && [ ! -e "$t/debug/deps/$(dh other 4).d" ] \
    && [ ! -e "$t/release/deps/$(dh app 7)" ] && [ ! -e "$t/release/deps/$(dh app 7).d" ]; echo $?)"
check "--apply keeps the newest artifact of a name, recent or not" \
  "$([ -f "$t/debug/deps/$(dh app 3)" ] && [ -f "$t/debug/deps/$(dh app 3).d" ] \
    && [ -f "$t/debug/deps/$(dh other 5)" ] && [ -f "$t/debug/deps/$(dh lone 6)" ] \
    && [ -f "$t/release/deps/$(dh app 8)" ]; echo $?)"
check "--apply never touches libraries or non-artifact files in deps/" \
  "$([ -f "$t/debug/deps/libserde-00000000000000aa.rlib" ] && [ -f "$t/debug/deps/libserde-00000000000000aa.rmeta" ] \
    && [ -f "$t/debug/deps/libmac-00000000000000bb.so" ] && [ -f "$t/debug/deps/plain-file" ]; echo $?)"
check "--apply keeps a lone non-executable hashed file" "$([ -f "$t/debug/deps/data-00000000000000cc" ]; echo $?)"
check "--apply reports what it pruned from deps" "$(grep -q 'pruned 4 stale test/bin artifact(s)' <<< "$out"; echo $?)"
check "--apply keeps worktrees under the cap (deps)" "$([ -d "$scratch/wt/old" ]; echo $?)"

# A recent artifact of an old name is kept; --incremental-age sets the cut.
deps_fixture
run --apply --cap 100G --incremental-age 13
check "--incremental-age 13 removes only artifacts older than 13 days" \
  "$([ ! -e "$t/debug/deps/$(dh app 1)" ] && [ ! -e "$t/debug/deps/$(dh other 4)" ] \
    && [ -f "$t/debug/deps/$(dh app 2)" ] && [ -f "$t/release/deps/$(dh app 7)" ]; echo $?)"
deps_fixture
run --apply --cap 100G --incremental-age 60
check "--incremental-age 60 removes no artifact" \
  "$([ -f "$t/debug/deps/$(dh app 1)" ] && ! grep -q 'stale test/bin artifacts' <<< "$out"; echo $?)"

# Worktree build folders, target-* and cross-target / flycheck layouts.
deps_fixture
mk_dep "$scratch/wt/dirty/target" debug app 21 9
mk_dep "$scratch/wt/dirty/target" debug app 22 1
mk_dep "$scratch/wt/dirty/target-alt" debug app 23 9
mk_dep "$scratch/wt/dirty/target-alt" debug app 24 1
mk_dep "$t/aarch64-apple-darwin" debug app 25 9
mk_dep "$t/aarch64-apple-darwin" debug app 26 1
mk_dep "$t/flycheck0" debug app 27 9
mk_dep "$t/flycheck0" debug app 28 1
mk_dep "$t/a/b" c app 29 9
mk_dep "$t/a/b" c app 30 1
run --apply --cap 100G
check "worktree build folders and target-* have their deps pruned" \
  "$([ ! -e "$scratch/wt/dirty/target/debug/deps/$(dh app 21)" ] && [ -f "$scratch/wt/dirty/target/debug/deps/$(dh app 22)" ] \
    && [ ! -e "$scratch/wt/dirty/target-alt/debug/deps/$(dh app 23)" ] && [ -f "$scratch/wt/dirty/target-alt/debug/deps/$(dh app 24)" ]; echo $?)"
check "cross-target and flycheck deps are pruned" \
  "$([ ! -e "$t/aarch64-apple-darwin/debug/deps/$(dh app 25)" ] && [ -f "$t/aarch64-apple-darwin/debug/deps/$(dh app 26)" ] \
    && [ ! -e "$t/flycheck0/debug/deps/$(dh app 27)" ] && [ -f "$t/flycheck0/debug/deps/$(dh app 28)" ]; echo $?)"
check "a deps dir deeper than 3 levels is not scanned" "$([ -f "$t/a/b/c/deps/$(dh app 29)" ]; echo $?)"
check "pruning a dirty worktree's deps keeps its work" "$([ -f "$scratch/wt/dirty/wip.txt" ]; echo $?)"

# Symlinks: never followed.
deps_fixture
rm -rf "$scratch/outside"
mk_dep "$scratch/outside" debug app 40 20
mk_dep "$scratch/outside" debug app 41 0
rm -rf "$t/release"
ln -s "$scratch/outside" "$t/release"
run --apply --cap 100G
check "a symlinked profile dir's deps is not pruned through" \
  "$([ -f "$scratch/outside/debug/deps/$(dh app 40)" ]; echo $?)"
check "real deps are still pruned next to a symlinked profile" "$([ ! -e "$t/debug/deps/$(dh app 1)" ]; echo $?)"

deps_fixture
rm -rf "$scratch/outside"
mk_dep "$scratch/outside" . app 40 20
mk_dep "$scratch/outside" . app 41 0
rm -rf "$t/release"
mkdir -p "$t/release"
ln -s "$scratch/outside/deps" "$t/release/deps"
run --apply --cap 100G
check "a symlinked deps dir is not pruned through" "$([ -f "$scratch/outside/deps/$(dh app 40)" ]; echo $?)"
check "a symlinked deps dir is reported" "$(grep -q 'skipped .*release/deps: symlink' <<< "$out"; echo $?)"

deps_fixture
rm -rf "$scratch/outside"
mk_dep "$scratch/outside" debug app 40 20
mk_dep "$scratch/outside" debug app 41 0
rm -rf "$scratch/wt/dirty/target"
ln -s "$scratch/outside" "$scratch/wt/dirty/target"
run --apply --cap 100G
check "a symlinked build folder's deps is not pruned through" \
  "$([ -f "$scratch/outside/debug/deps/$(dh app 40)" ]; echo $?)"
rm -rf "$scratch/outside"

# A file symlinked inside deps/ is never removed, nor followed.
deps_fixture
rm -rf "$scratch/outside"
mkdir -p "$scratch/outside"
head -c 4096 /dev/zero > "$scratch/outside/real"
chmod +x "$scratch/outside/real"
ln -s "$scratch/outside/real" "$t/debug/deps/$(dh app 50)"
touch_ago 40 "$t/debug/deps/$(dh app 1)"
run --apply --cap 100G
check "a symlink inside deps/ is neither removed nor followed" \
  "$([ -L "$t/debug/deps/$(dh app 50)" ] && [ -f "$scratch/outside/real" ]; echo $?)"
rm -rf "$scratch/outside"

# A binary running from inside the build folder skips it.
deps_fixture
mkdir -p "$t/release"
cp "$(command -v sleep)" "$t/release/sleep"
"$t/release/sleep" 300 &
pid_e=$!
sleep 0.3
run --apply --cap 100G
kill "$pid_e" 2> /dev/null || true
wait "$pid_e" 2> /dev/null || true
check "a running binary skips deps pruning of that build folder" \
  "$([ -f "$t/debug/deps/$(dh app 1)" ] && grep -q 'skipped .*target: running process' <<< "$out"; echo $?)"

if [ -r /proc/self/exe ]; then
  deps_fixture
  mkdir -p "$t/debug"
  (exec 9> "$t/debug/.cargo-lock"; exec sleep 300) &
  pid_f=$!
  sleep 0.3
  run --apply --cap 100G
  kill "$pid_f" 2> /dev/null || true
  wait "$pid_f" 2> /dev/null || true
  check "a held .cargo-lock skips deps pruning with a message" \
    "$([ -f "$t/debug/deps/$(dh app 1)" ] && grep -q 'skipped .*target: cargo is building here' <<< "$out"; echo $?)"
fi

# The cap decision uses the total after pruning deps.
deps_fixture
cap=$(($(total_kib) - 100))
run --apply --cap "${cap}K"
check "deps pruning that brings the total under the cap keeps every worktree" \
  "$([ -d "$scratch/wt/old" ] && [ -d "$scratch/wt/new" ] && grep -q 'under the cap: nothing to remove' <<< "$out"; echo $?)"
check "the stale artifacts were pruned in that run" "$([ ! -e "$t/debug/deps/$(dh app 1)" ]; echo $?)"

# Names: a stem with dashes, a shared stem, an mtime tie, odd names.
deps_fixture
mk_dep "$t" debug my-app 60 20
mk_dep "$t" debug my-app 61 10
mk_dep "$t" debug pkg 62 30
mk_dep "$t" debug pkg 63 20
mk_dep "$t" debug tie 64 20
mk_dep "$t" debug tie 65 20
nlname="nl"$'\n'"x-$(printf '%016x' 66)"
if head -c 1024 /dev/zero > "$t/debug/deps/$nlname" 2> /dev/null; then
  chmod +x "$t/debug/deps/$nlname"
  touch_ago 40 "$t/debug/deps/$nlname"
else
  nlname=""
fi
run --apply --cap 100G
check "a stem with dashes groups by its whole name: the older hash goes" \
  "$([ ! -e "$t/debug/deps/$(dh my-app 60)" ] && [ -f "$t/debug/deps/$(dh my-app 61)" ]; echo $?)"
check "two old artifacts sharing a stem: only the newest is kept" \
  "$([ ! -e "$t/debug/deps/$(dh pkg 62)" ] && [ -f "$t/debug/deps/$(dh pkg 63)" ]; echo $?)"
check "an mtime tie keeps both" "$([ -f "$t/debug/deps/$(dh tie 64)" ] && [ -f "$t/debug/deps/$(dh tie 65)" ]; echo $?)"
if [ -n "$nlname" ]; then
  check "a name with a newline is never touched" "$([ -f "$t/debug/deps/$nlname" ]; echo $?)"
  check "other stale artifacts are still pruned beside it" "$([ ! -e "$t/debug/deps/$(dh app 1)" ]; echo $?)"
fi

# Bad arguments stop before anything is listed.
fixture
run --cap lots
check "a bad size exits 2" "$([ "$code" = 2 ] && grep -q 'bad size' <<< "$out"; echo $?)"
run --base no-such-ref
check "a missing base ref exits 2" "$([ "$code" = 2 ] && grep -q 'base ref not found' <<< "$out"; echo $?)"
run --incremental-age soon
check "a bad incremental age exits 2" "$([ "$code" = 2 ] && grep -q 'bad age' <<< "$out"; echo $?)"
run --incremental-age 0
check "an incremental age of 0 exits 2" "$([ "$code" = 2 ] && grep -q 'bad age' <<< "$out"; echo $?)"
run --nope
check "an unknown argument exits 2" "$([ "$code" = 2 ]; echo $?)"

echo
echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
