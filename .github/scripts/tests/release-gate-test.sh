#!/usr/bin/env bash
# shellcheck disable=SC2016 # `${{ matrix.name }}` is a literal job name.
# Tests for release-gate.sh. Needs jq but no network: a fake `gh` on PATH
# serves sample JSON shaped like `gh run list --json` and `gh run view --json`.
# Usage: .github/scripts/tests/release-gate-test.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/../release-gate.sh"
workflows="$here/../../workflows"

scratch="$(mktemp -d "$here/.scratch.XXXXXX")"
trap 'rm -rf "$scratch"' EXIT

mkdir "$scratch/bin"
cat > "$scratch/bin/gh" <<'GH'
#!/usr/bin/env bash
# `gh run list` prints $FIXTURES/<workflow>.json without filtering, so the
# script's own filters are what is tested; `gh run view <id>` prints run-<id>.json.
case "$1 $2" in
  "run list")
    while [ "$#" -gt 0 ]; do
      if [ "$1" = --workflow ]; then workflow=$2; fi
      shift
    done
    cat "$FIXTURES/$workflow.json" 2>/dev/null || { [ ! -e "$FIXTURES/api-down" ] && echo '[]'; }
    ;;
  "api "*) cat "$FIXTURES/head" ;;
  "run view") cat "$FIXTURES/run-$3.json" ;;
  *) exit 1 ;;
esac
GH
chmod +x "$scratch/bin/gh"

sha=1111111111111111111111111111111111111111
other=2222222222222222222222222222222222222222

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

job() { # job <name> <conclusion> [status]
  jq -cn --arg name "$1" --arg conclusion "$2" --arg status "${3:-completed}" \
    '{name: $name, conclusion: $conclusion, status: $status}'
}

run_json() { # run_json <id> <status> <job>...
  local id=$1 status=$2
  shift 2
  printf '%s\n' "$@" | jq -s --arg status "$status" '{status: $status, jobs: .}' > "$FIXTURES/run-$id.json"
}

list_json() { # list_json <workflow> <id>:<sha>:<branch>:<event>...
  local file="$FIXTURES/$1.json"
  shift
  printf '%s\n' "$@" | jq -R -s 'split("\n") | map(select(. != "") | split(":")
    | {databaseId: (.[0] | tonumber), headSha: .[1], headBranch: .[2], event: .[3]})' > "$file"
}

ci_jobs=(
  "$(job 'Linux (Ubuntu 24.04)' success)"
  "$(job 'Linux (Ubuntu 26.04)' success)"
  "$(job 'MSRV (1.88)' success)"
  "$(job 'Remote git on git 2.32' success)"
  "$(job 'Linux namespaces (Ubuntu 24.04)' success)"
  "$(job 'Linux namespaces (Ubuntu 26.04)' success)"
)
arm="$(job 'macOS (arm64)' success)"
intel="$(job 'macOS (Intel x86_64)' success)"
plan="$(job 'Already green?' success)"

# new_case: a fixture folder where both workflows are green.
new_case() {
  FIXTURES="$(mktemp -d "$scratch/case.XXXXXX")"
  export FIXTURES
  echo "$sha" > "$FIXTURES/head"
  list_json ci.yml "1:$sha:main:push"
  run_json 1 completed "${ci_jobs[@]}"
  list_json macos.yml "2:$sha:main:schedule"
  run_json 2 completed "$plan" "$arm" "$intel"
}

# gate <workflow>...: leaves the exit code in $rc and the output in $out.
gate() {
  rc=0
  out="$(PATH="$scratch/bin:$PATH" GITHUB_REPOSITORY=o/r "$script" "$sha" main "$@" 2>&1)" || rc=$?
}

passes() { gate ci macos; check "$1" "$([ "$rc" -eq 0 ]; echo $?)"; }
blocks() { # blocks <name> <text the message must have>
  gate ci macos
  check "$1" "$([ "$rc" -eq 1 ] && grep -qF -- "$2" <<<"$out"; echo $?)"
}

new_case
passes "green ci and green scheduled macOS"

new_case
list_json macos.yml "2:$sha:main:workflow_dispatch"
passes "a macOS run started by hand on main counts"

new_case
list_json macos.yml
blocks "missing macOS run" "gh workflow run macos.yml --ref main"

new_case
list_json ci.yml
blocks "missing CI run" "ci.yml has no green run"

new_case
run_json 2 completed "$plan" "$arm" "$(job 'macOS (Intel x86_64)' cancelled)"
blocks "cancelled macOS job" "gh run rerun 2 --failed"

new_case
run_json 2 completed "$plan" "$(job 'macOS (arm64)' failure)" "$intel"
blocks "failed macOS job" "macOS (arm64): failure"

new_case
run_json 2 completed "$plan" "$(job '${{ matrix.name }}' skipped)"
blocks "skipped macOS jobs" "macOS (arm64): missing"

new_case
run_json 2 completed "$plan" "$arm"
blocks "one macOS architecture only" "macOS (Intel x86_64): missing"

new_case
run_json 1 completed "${ci_jobs[@]:0:3}" "$(job 'Remote git on git 2.32' skipped)"
blocks "skipped required CI job" "Remote git on git 2.32: skipped"

new_case
run_json 1 completed "${ci_jobs[@]:0:4}" "${ci_jobs[5]}"
blocks "missing Linux namespaces job on 24.04" "Linux namespaces (Ubuntu 24.04): missing"

new_case
run_json 1 completed "${ci_jobs[@]:0:5}"
blocks "missing Linux namespaces job on 26.04" "Linux namespaces (Ubuntu 26.04): missing"

new_case
run_json 1 completed "${ci_jobs[@]}" "$(job 'A new job' failure)"
blocks "failed job that is not on the required list" "A new job: failure"

new_case
list_json macos.yml "2:$other:main:schedule"
blocks "green run of another commit" "gh workflow run macos.yml"

new_case
list_json macos.yml "2:$sha:feature:workflow_dispatch"
blocks "green macOS run of another branch" "gh workflow run macos.yml"

new_case
list_json ci.yml "1:$sha:main:pull_request"
blocks "green CI run of another event" "ci.yml has no green run"

new_case
run_json 2 completed "$plan" "$arm" "$intel" \
  "$(job 'Real codex (macOS (arm64))' failure)" \
  "$(job 'Real codex (macOS (Intel x86_64))' cancelled)"
passes "failed and cancelled Real codex jobs are optional"

new_case
run_json 2 in_progress "$plan" "$arm" "$intel" "$(job 'Real codex (macOS (arm64))' '' queued)"
passes "a Real codex job still queued does not block"

new_case
run_json 2 in_progress "$plan" "$arm" "$(job 'macOS (Intel x86_64)' '' in_progress)"
blocks "run still going" "gh run watch 2"

new_case
list_json macos.yml "3:$sha:main:workflow_dispatch" "2:$sha:main:schedule"
run_json 3 completed "$plan" "$(job '${{ matrix.name }}' skipped)"
passes "an older green run counts after a newer skipped one"

new_case
rm "$FIXTURES/macos.yml.json"
touch "$FIXTURES/api-down"
blocks "API error" "Could not list the runs of macos.yml"

new_case
list_json macos.yml
GATE_QUIET=1 gate macos
check "quiet mode says nothing when there is no green run" "$([ "$rc" -eq 1 ] && [ -z "$out" ]; echo $?)"

# An unreadable answer about a run is never green.
for bad in '' 'not json' '{}' '{"status":"completed","jobs":null}'; do
  new_case
  printf '%s' "$bad" > "$FIXTURES/run-2.json"
  blocks "unreadable run view: '$bad'" "Could not read the jobs of macos.yml run 2"
done

# macos.yml can only be started on the head of main.
never_dispatch() { # never_dispatch <name> <text the message must have>
  gate ci macos
  check "$1" "$([ "$rc" -eq 1 ] && grep -qF -- "$2" <<<"$out" && ! grep -qF 'workflow run macos.yml' <<<"$out"; echo $?)"
}

new_case
list_json macos.yml
echo "$other" > "$FIXTURES/head"
never_dispatch "older commit: no dispatch suggested" "no longer the head of main"

new_case
list_json macos.yml
rm "$FIXTURES/head"
never_dispatch "unknown head: no dispatch suggested" "Could not read the head of main"

# The required names are job names: renaming a job must fail here, not on
# release day.
for name in 'Linux (Ubuntu 24.04)' 'Linux (Ubuntu 26.04)' 'MSRV (1.88)' 'Remote git on git 2.32' \
  'Linux namespaces (Ubuntu 24.04)' 'Linux namespaces (Ubuntu 26.04)'; do
  check "ci.yml has the job '$name'" "$(grep -qF -- "name: $name" "$workflows/ci.yml"; echo $?)"
done
for name in 'macOS (arm64)' 'macOS (Intel x86_64)'; do
  check "macos.yml has the job '$name'" "$(grep -qF -- "name: $name" "$workflows/macos.yml"; echo $?)"
done

echo
echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
