#!/usr/bin/env bash
# Lists the git worktrees and build folders of this repository with their size,
# branch and merge state, and says what removing each one affects. With
# --apply it removes the oldest merged worktrees, with their build folders and
# local branches, until the total is under the size cap.
#
# Never touched: the main checkout, the worktree this runs from, a locked
# worktree, the worktree of the base branch, a worktree with uncommitted
# changes (untracked files included, whatever the git config), a worktree
# whose commits are not all in the base ref, and a worktree with a running
# process whose executable lives inside it (a release binary in target/). That
# check reads /proc on Linux and `ps` on macOS; on other systems, or when
# some process cannot be read, it prints a note saying so.
# Build folders are only listed, never removed on their own: removing one
# costs a rebuild and nothing else (`cargo clean`).
#
# Stale incremental cache: cargo creates a new `<crate>-<hash>` dir under
# <target>/<profile>/incremental/ when build metadata changes and never removes
# the old ones. For every build folder, the dirs there (any profile, also under
# a target triple or flycheck*: an `incremental` dir 2 or 3 levels down) not
# modified for --incremental-age days are listed with count and size; --apply
# removes them and nothing else in the build folder. They are compiler cache:
# a stale one costs at most a slower next build of that crate. This is
# independent of --cap and applies even under it. A build folder is skipped
# when a process runs a binary from inside it, or when cargo/rustc is building
# there (a `.cargo-lock` held open, or a cargo/rustc process whose cwd or
# arguments are inside the worktree); where that cannot be detected the
# pruning is skipped with a note.
#
# Stale test/bin artifacts: cargo also never removes old copies of the test and
# binary executables in <target>/<profile>/deps/ (`<name>-<16 hex>`, one per
# build metadata hash). For every build folder, in every `deps` dir found where
# `incremental` is looked for, those executables not modified for
# --incremental-age days are listed with count and size, always keeping the
# newest of each <name>, and --apply removes them with their `.d`, `.dwp` and
# `.pdb` files. Libraries (`.rlib`, `.rmeta`, `.so`, `.dylib`), build scripts
# output and any file that is not an executable `<name>-<16 hex>` are never
# touched, and neither is a symlink. Same skips and cap rules as the
# incremental cache; the next `cargo test` rebuilds what it needs.
#
# Usage: scripts/clean-builds.sh [--apply] [--cap SIZE] [--base REF]
#                                [--incremental-age DAYS]
#   --apply     remove instead of only listing
#   --cap SIZE  total size to stay under, as a number with K, M or G
#               (default 40G); merged worktrees are removed oldest first
#   --base REF  where merged commits are (default origin/main); run
#               `git fetch` first so it is current
#   --incremental-age DAYS
#               incremental cache dirs and deps/ test/bin artifacts older
#               than this are stale (default 3, at least 1)
set -euo pipefail

usage() {
  sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'
}

apply=0
cap="40G"
base="origin/main"
age=3
while [ $# -gt 0 ]; do
  case "$1" in
    --apply) apply=1 ;;
    --cap) cap="${2:?--cap needs a size}"; shift ;;
    --base) base="${2:?--base needs a ref}"; shift ;;
    --incremental-age) age="${2:?--incremental-age needs a number of days}"; shift ;;
    -h | --help) usage; exit 0 ;;
    *) echo "clean-builds: unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

# to_kib <size>: 40G, 512M, 100K or a plain number of KiB.
to_kib() {
  local n="${1%[KkMmGg]}" unit="${1#"${1%[KkMmGg]}"}"
  case "$n" in '' | *[!0-9]*) echo "clean-builds: bad size: $1" >&2; exit 2 ;; esac
  case "$unit" in
    G | g) echo $((n * 1024 * 1024)) ;;
    M | m) echo $((n * 1024)) ;;
    *) echo "$n" ;;
  esac
}

# human <kib>
human() {
  local k="$1"
  if [ "$k" -ge 1048576 ]; then
    awk -v k="$k" 'BEGIN { printf "%.1fG", k / 1048576 }'
  elif [ "$k" -ge 1024 ]; then
    echo "$((k / 1024))M"
  else
    echo "${k}K"
  fi
}

# size_kib <path>: 0 when it is gone.
size_kib() {
  # First line only: a name with a newline makes du print more than one.
  if [ -e "$1" ]; then du -sk "$1" 2> /dev/null | awk 'NR == 1 { print $1 }'; else echo 0; fi
}

# running_in <dir>: sets `running` to one running executable under <dir> and
# succeeds, or fails when there is none. Not called in a subshell: it sets
# proc_check=0 when running executables cannot be listed here, and
# proc_unreadable=1 when some process could not be read, so the listing can
# say the check is incomplete. Only an executable counts, not a shell whose
# cwd is inside <dir>.
proc_check=1
proc_unreadable=0
running=""
running_in() {
  local given="${1%/}" canon link exe pid
  canon="$(cd "$1" 2> /dev/null && pwd -P)" || canon="$given"
  running=""
  if [ -r /proc/self/exe ]; then
    for link in /proc/[0-9]*/exe; do
      if ! exe="$(readlink "$link" 2> /dev/null)"; then
        pid="${link%/exe}"
        [ -e "$pid" ] && proc_unreadable=1
        continue
      fi
      exe="${exe% (deleted)}"
      case "$exe" in
        "$canon"/* | "$given"/*) running="$exe"; return 0 ;;
      esac
    done
    return 1
  fi
  # macOS: `comm` is the full path of the executable. Other systems report a
  # basename, so it could never match: say the check is skipped instead.
  if [ "$(uname -s)" = Darwin ] && exe="$(ps -axo comm= 2> /dev/null)"; then
    running="$(printf '%s\n' "$exe" \
      | awk -v a="$canon/" -v b="$given/" 'index($0, a) == 1 || index($0, b) == 1 { print; exit }')"
    [ -n "$running" ]
    return
  fi
  proc_check=0
  return 1
}

case "$age" in '' | *[!0-9]*) echo "clean-builds: bad age: $age (days)" >&2; exit 2 ;; esac
age=$((10#$age))
[ "$age" -ge 1 ] || { echo "clean-builds: bad age: $age (days, at least 1)" >&2; exit 2; }

# building_in <dir>: sets `building` to what shows cargo or rustc working in
# the worktree that holds the build folder <dir> and succeeds, or fails when
# nothing does. Not called in a subshell: it sets build_check=0 when this
# system cannot tell. Linux reads /proc (a `.cargo-lock` open in <dir>, or a
# cargo/rustc process with its cwd or arguments in the worktree); macOS reads
# the arguments of `ps`.
build_check=1
building=""
building_in() {
  local given="${1%/}" canon root pid t comm cwd args
  canon="$(cd "$1" 2> /dev/null && pwd -P)" || canon="$given"
  root="$(dirname "$canon")"
  building=""
  if [ -r /proc/self/exe ]; then
    # One readlink for every open file of every process (a call per file
    # would fork thousands of times).
    t="$(readlink /proc/[0-9]*/fd/* 2> /dev/null \
      | awk -v a="$canon/" -v b="$given/" \
        '!f && (index($0, a) == 1 || index($0, b) == 1) && $0 ~ /\/\.cargo-lock$/ { print; f = 1 }' || true)"
    if [ -n "$t" ]; then
      building="$t held open"
      return 0
    fi
    for pid in /proc/[0-9]*; do
      comm=""
      { read -r comm < "$pid/comm"; } 2> /dev/null || continue
      case "$comm" in cargo* | rustc*) ;; *) continue ;; esac
      cwd="$(readlink "$pid/cwd" 2> /dev/null)" || cwd=""
      case "$cwd" in
        "$root" | "$root"/*) building="$comm (cwd $cwd)"; return 0 ;;
      esac
      args="$(tr '\0' ' ' 2> /dev/null < "$pid/cmdline")" || args=""
      case "$args" in
        *"$root"/* | *"$root "*) building="$comm"; return 0 ;;
      esac
    done
    return 1
  fi
  if [ "$(uname -s)" = Darwin ] && args="$(ps -axo command= 2> /dev/null)"; then
    building="$(printf '%s\n' "$args" | awk -v r="$root/" '
      { n = split($1, a, "/"); b = a[n] }
      (b ~ /^cargo/ || b ~ /^rustc/) && index($0, r) { print b; exit }')"
    [ -n "$building" ]
    return
  fi
  build_check=0
  return 1
}

# stale_scan <build folder>: sets the arrays stale_paths (the dirs directly
# under an `incremental` dir not modified for $age days) and stale_notes (what
# was skipped and why), and stale_n and stale_kib. An `incremental` dir is
# looked for 2 or 3 levels down (<build>/<profile>/incremental, and
# <build>/<triple>/<profile>/incremental or <build>/flycheck*/<profile>/...).
# Nothing reached through a symlink is ever a candidate, and an `incremental`
# dir whose real path is not inside the real build folder is skipped. Arrays,
# NUL-separated find output: a name with a newline stays one name.
stale_n=0
stale_kib=0
stale_paths=()
stale_notes=()
stale_scan() {
  local build="$1" canon inc incc d
  stale_n=0
  stale_kib=0
  stale_paths=()
  stale_notes=()
  if [ -L "$build" ]; then
    stale_notes+=("skipped $build: symlink")
    return 0
  fi
  canon="$(cd "$build" 2> /dev/null && pwd -P)" || return 0
  # A symlink to a directory where a profile or triple dir, or `incremental`
  # itself, would be: named, never followed.
  while IFS= read -r -d '' d; do
    [ -d "$d" ] || continue
    stale_notes+=("skipped $d: symlink")
  done < <(find "$build" -mindepth 1 -maxdepth 3 -type l ! -name deps -print0 2> /dev/null)
  while IFS= read -r -d '' inc; do
    incc="$(cd "$inc" 2> /dev/null && pwd -P)" || continue
    case "$incc" in
      "$canon"/*) ;;
      *) stale_notes+=("skipped $inc: outside the build folder"); continue ;;
    esac
    while IFS= read -r -d '' d; do
      stale_n=$((stale_n + 1))
      stale_kib=$((stale_kib + $(size_kib "$d")))
      stale_paths+=("$d")
    done < <(find "$inc" -mindepth 1 -maxdepth 1 -type d -mmin "+$((age * 1440))" -print0 2> /dev/null)
  done < <(find "$build" -mindepth 2 -maxdepth 3 -name incremental -type d -print0 2> /dev/null)
}

# deps_scan <build folder>: sets the arrays deps_paths (the stale test/bin
# artifacts in every `deps` dir, 2 or 3 levels down like `incremental`, with
# their .d/.dwp/.pdb files) and deps_notes (what was skipped and why), and
# deps_n (artifacts) and deps_kib (artifacts and sidecars). An artifact is a
# regular, executable, non-symlink file named `<name>-<16 hex>` with no
# extension; the newest of each <name> (by mtime, in its deps dir) is never
# a candidate, however old. A symlinked `deps` dir is skipped and named, and so
# is one whose real path is not inside the real build folder.
deps_hex_re='-[0-9a-f]{16}$'
deps_n=0
deps_kib=0
deps_paths=()
deps_notes=()
deps_scan() {
  local build="$1" canon dd ddc d f base stem mt now cut kib
  local re='^(.+)-[0-9a-f]{16}$' rows
  deps_n=0
  deps_kib=0
  deps_paths=()
  deps_notes=()
  [ ! -L "$build" ] || return 0
  canon="$(cd "$build" 2> /dev/null && pwd -P)" || return 0
  while IFS= read -r -d '' d; do
    [ -d "$d" ] || continue
    deps_notes+=("skipped $d: symlink")
  done < <(find "$build" -mindepth 2 -maxdepth 3 -name deps -type l -print0 2> /dev/null)
  now="$(date +%s)"
  cut=$((now - age * 86400))
  while IFS= read -r -d '' dd; do
    ddc="$(cd "$dd" 2> /dev/null && pwd -P)" || continue
    case "$ddc" in
      "$canon"/*) ;;
      *) deps_notes+=("skipped $dd: outside the build folder"); continue ;;
    esac
    # "<name>\t<mtime>\t<file name>" per artifact. `.` in a bash regex also
    # matches a newline, so names with a newline or a tab are skipped here:
    # one line is one file.
    rows=""
    for f in "$ddc"/*; do
      base="${f##*/}"
      case "$base" in *$'\n'* | *$'\t'*) continue ;; esac
      [[ "$base" =~ $re ]] || continue
      stem="${BASH_REMATCH[1]}"
      [ -f "$f" ] && [ ! -L "$f" ] && [ -x "$f" ] || continue
      mt="$(stat -c %Y "$f" 2> /dev/null || stat -f %m "$f" 2> /dev/null)" || continue
      rows="$rows$stem	$mt	$base
"
    done
    [ -n "$rows" ] || continue
    while IFS= read -r base; do
      [ -n "$base" ] || continue
      deps_n=$((deps_n + 1))
      for f in "$base" "$base.d" "$base.dwp" "$base.pdb"; do
        if [ -f "$dd/$f" ] && [ ! -L "$dd/$f" ]; then
          kib="$(size_kib "$dd/$f")"
          deps_kib=$((deps_kib + kib))
          deps_paths+=("$dd/$f")
        fi
      done
    done < <(printf '%s' "$rows" | awk -F '\t' -v cut="$cut" '
      { if (!($1 in newest) || $2 > newest[$1]) newest[$1] = $2; n++; stem[n] = $1; mt[n] = $2; nm[n] = $3 }
      END { for (i = 1; i <= n; i++) if (mt[i] < cut && mt[i] < newest[stem[i]]) print nm[i] }')
  done < <(find "$build" -mindepth 2 -maxdepth 3 -name deps -type d -print0 2> /dev/null)
}

cap_kib="$(to_kib "$cap")"
git rev-parse --git-dir > /dev/null 2>&1 || { echo "clean-builds: not in a git repository" >&2; exit 2; }
git rev-parse --verify --quiet "$base^{commit}" > /dev/null \
  || { echo "clean-builds: base ref not found: $base" >&2; exit 2; }
here="$(git rev-parse --show-toplevel)"
# The base's own branch is in the base by definition: never "merged".
base_branch="$(git rev-parse --symbolic-full-name "$base")"

# One line per worktree: path, branch (or "-"), locked (0/1). The first one
# git lists is the main checkout.
worktrees="$(git worktree list --porcelain | awk '
  /^worktree / { if (path != "") print path "\t" branch "\t" locked; path = substr($0, 10); branch = "-"; locked = 0 }
  /^branch /   { branch = substr($0, 8); sub("^refs/heads/", "", branch) }
  /^locked/    { locked = 1 }
  END          { if (path != "") print path "\t" branch "\t" locked }')"
main_path="$(printf '%s\n' "$worktrees" | head -n 1 | cut -f 1)"

total=0
builds=() # every build folder listed
candidates="" # "<commit time>\t<kib>\t<path>\t<branch>" of removable worktrees
printf '%-8s %8s  %-10s %-34s %s\n' KIND SIZE STATE BRANCH PATH

while IFS="$(printf '\t')" read -r path branch locked; do
  [ -n "$path" ] || continue
  kib="$(size_kib "$path")"
  total=$((total + kib))
  if [ "$path" = "$main_path" ]; then
    state="main"
    effect="the main checkout: never removed"
  elif [ "$path" = "$here" ]; then
    state="current"
    effect="this script runs here: not removed"
  elif [ "$locked" = 1 ]; then
    state="locked"
    effect="locked worktree: not removed"
  elif [ "refs/heads/$branch" = "$base_branch" ]; then
    state="base"
    effect="holds the base branch: not removed"
  elif [ ! -d "$path" ]; then
    state="missing"
    effect="folder is gone: run git worktree prune"
  elif [ -n "$(git -C "$path" status --porcelain --untracked-files=normal 2> /dev/null)" ]; then
    state="dirty"
    effect="uncommitted changes: not removed"
  elif ! git merge-base --is-ancestor "$(git -C "$path" rev-parse HEAD)" "$base"; then
    state="unmerged"
    effect="commits not in $base: not removed"
  elif running_in "$path"; then
    state="running"
    effect="running process: not removed ($running)"
  else
    state="merged"
    effect="its commits are in $base; ignored files (build output) go with it"
    when="$(git -C "$path" log -1 --format=%ct HEAD)"
    candidates="$candidates$when	$kib	$path	$branch
"
  fi
  printf '%-8s %8s  %-10s %-34s %s\n' worktree "$(human "$kib")" "$state" "$branch" "$path"
  printf '%-8s %8s  %-10s %-34s   %s\n' "" "" "" "" "$effect"
  for build in "$path"/target "$path"/target-*; do
    [ -d "$build" ] || continue
    printf '%-8s %8s  %-10s %-34s %s\n' build "$(human "$(size_kib "$build")")" "" "" "$build"
    printf '%-8s %8s  %-10s %-34s   %s\n' "" "" "" "" "compiler output only: removing it costs a rebuild"
    builds+=("$build")
    stale_scan "$build"
    if [ "$stale_n" -gt 0 ]; then
      printf '%-8s %8s  %-10s %-34s   %s\n' "" "" "" "" \
        "stale incremental cache: $stale_n dir(s), $(human "$stale_kib"), older than $age days"
    fi
    deps_scan "$build"
    if [ "$deps_n" -gt 0 ]; then
      printf '%-8s %8s  %-10s %-34s   %s\n' "" "" "" "" \
        "stale test/bin artifacts: $deps_n file(s), $(human "$deps_kib"), older than $age days (newest of each name kept)"
    fi
  done
done <<EOF
$worktrees
EOF

# Stale incremental cache: independent of the cap and of the worktree removal
# below, so it runs first and applies even under the cap.
prune_header=0
pruned_total=0
for build in ${builds[@]+"${builds[@]}"}; do
  stale_scan "$build"
  if [ "$stale_n" -eq 0 ] && [ "${#stale_notes[@]}" -eq 0 ]; then
    continue
  fi
  if [ "$prune_header" = 0 ]; then
    prune_header=1
    echo
    echo "stale incremental cache (older than $age days; independent of --cap: applies even under the cap)"
  fi
  for note in ${stale_notes[@]+"${stale_notes[@]}"}; do
    echo "    $note"
  done
  [ "$stale_n" -gt 0 ] || continue
  echo "  $build: $stale_n dir(s), $(human "$stale_kib")"
  if running_in "$build"; then
    echo "    skipped $build: running process ($running)"
    continue
  fi
  if building_in "$build"; then
    echo "    skipped $build: cargo is building here ($building)"
    continue
  fi
  if [ "$build_check" = 0 ]; then
    echo "    skipped $build: cannot tell here whether cargo is building"
    continue
  fi
  pruned=0
  pruned_kib=0
  listed=0
  for d in "${stale_paths[@]}"; do
    if [ "$apply" = 0 ]; then
      # A long list helps nobody: show the first ten, count the rest.
      listed=$((listed + 1))
      if [ "$listed" -le 10 ]; then
        echo "    would remove $d ($(human "$(size_kib "$d")"))"
      elif [ "$listed" = 11 ]; then
        echo "    ... and $((stale_n - 10)) more"
      fi
      continue
    fi
    case "$d" in
      */incremental/?*) ;;
      *) continue ;;
    esac
    [ ! -L "$d" ] || continue
    dkib="$(size_kib "$d")"
    rm -rf -- "$d"
    pruned=$((pruned + 1))
    pruned_kib=$((pruned_kib + dkib))
  done
  if [ "$apply" = 1 ]; then
    echo "    pruned $pruned stale incremental dir(s) from $build ($(human "$pruned_kib"))"
    pruned_total=$((pruned_total + pruned_kib))
  fi
done
if [ "$prune_header" = 1 ] && [ "$apply" = 0 ]; then
  echo "  dry run: pass --apply to remove them (compiler cache only: costs at most a slower next build)"
fi

# Stale test/bin artifacts in deps/: same rules as the incremental cache above.
deps_header=0
for build in ${builds[@]+"${builds[@]}"}; do
  deps_scan "$build"
  if [ "$deps_n" -eq 0 ] && [ "${#deps_notes[@]}" -eq 0 ]; then
    continue
  fi
  if [ "$deps_header" = 0 ]; then
    deps_header=1
    echo
    echo "stale test/bin artifacts in deps/ (older than $age days, newest of each name kept; independent of --cap: applies even under the cap)"
  fi
  for note in ${deps_notes[@]+"${deps_notes[@]}"}; do
    echo "    $note"
  done
  [ "$deps_n" -gt 0 ] || continue
  echo "  $build: $deps_n file(s), $(human "$deps_kib")"
  if running_in "$build"; then
    echo "    skipped $build: running process ($running)"
    continue
  fi
  if building_in "$build"; then
    echo "    skipped $build: cargo is building here ($building)"
    continue
  fi
  if [ "$build_check" = 0 ]; then
    echo "    skipped $build: cannot tell here whether cargo is building"
    continue
  fi
  pruned=0
  pruned_kib=0
  listed=0
  for d in "${deps_paths[@]}"; do
    if [ "$apply" = 0 ]; then
      # Only artifacts are listed; their sidecars go with them.
      [[ "${d##*/}" =~ $deps_hex_re ]] || continue
      listed=$((listed + 1))
      if [ "$listed" -le 10 ]; then
        echo "    would remove $d ($(human "$(size_kib "$d")"))"
      elif [ "$listed" = 11 ]; then
        echo "    ... and $((deps_n - 10)) more"
      fi
      continue
    fi
    case "$d" in
      */deps/?*) ;;
      *) continue ;;
    esac
    [ ! -L "$d" ] || continue
    [ -f "$d" ] || continue
    dkib="$(size_kib "$d")"
    rm -f -- "$d"
    pruned_kib=$((pruned_kib + dkib))
    if [[ "${d##*/}" =~ $deps_hex_re ]]; then pruned=$((pruned + 1)); fi
  done
  if [ "$apply" = 1 ]; then
    echo "    pruned $pruned stale test/bin artifact(s) from $build ($(human "$pruned_kib"))"
    pruned_total=$((pruned_total + pruned_kib))
  fi
done
if [ "$deps_header" = 1 ] && [ "$apply" = 0 ]; then
  echo "  dry run: pass --apply to remove them (compiler output only: the next build recreates what it needs)"
fi

echo
if [ "$proc_check" = 0 ]; then
  echo "note: cannot list running processes here: a running binary is not detected"
fi
if [ "$proc_unreadable" = 1 ]; then
  echo "note: some processes could not be read: a binary they run is not detected"
fi
if [ "$pruned_total" -gt 0 ]; then
  total=$((total - pruned_total))
  echo "(sizes above were measured before pruning $(human "$pruned_total") of incremental cache and stale artifacts)"
fi
echo "total $(human "$total"), cap $(human "$cap_kib")"
if [ "$total" -le "$cap_kib" ]; then
  echo "under the cap: nothing to remove"
  exit 0
fi
if [ -z "$candidates" ]; then
  echo "over the cap, but no merged clean worktree to remove"
  echo "the build folders listed above are compiler output: \`cargo clean\` in a checkout frees its own"
  exit 0
fi

removed=0
while IFS="$(printf '\t')" read -r _ kib path branch; do
  [ -n "$path" ] || continue
  [ "$total" -gt "$cap_kib" ] || break
  # Measured again: pruning may have shrunk it since the listing.
  [ "$apply" = 0 ] || kib="$(size_kib "$path")"
  if [ "$apply" = 0 ]; then
    echo "would remove $path ($(human "$kib"))"
  else
    git worktree remove "$path"
    # Its commits are in the base: -D is safe, and -d would compare with
    # whatever the main checkout has checked out instead of the base.
    if [ "$branch" != "-" ] && git merge-base --is-ancestor "$branch" "$base"; then
      git branch -D "$branch" > /dev/null
    fi
    echo "removed $path ($(human "$kib"))"
  fi
  removed=$((removed + 1))
  total=$((total - kib))
done <<EOF
$(printf '%s' "$candidates" | sort -n)
EOF

echo "never removes a build folder on its own: it goes only with its merged worktree"
if [ "$apply" = 0 ]; then
  echo "dry run: pass --apply to remove $removed worktree(s)"
else
  git worktree prune
  echo "total now $(human "$total")"
fi
