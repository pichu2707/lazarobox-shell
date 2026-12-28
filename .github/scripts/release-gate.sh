#!/usr/bin/env bash
# Is there a green run of each named workflow for this exact commit and branch?
#
# Usage: release-gate.sh <sha> <branch> <ci|macos>...
#   ci     ci.yml push runs: Linux, MSRV, remote git and the Linux namespace
#          tests (the only job where the command containment really runs)
#   macos  macos.yml scheduled or hand-started runs: arm64 and Intel
#
# A run is green when every required job is present and every job succeeded.
# The "Real codex" jobs are optional: they depend on npm and api.openai.com and
# never block anything. Exit code 0 when every workflow has a green run.
#
# Needs `gh` (GH_TOKEN, actions: read), `jq` and GITHUB_REPOSITORY.
# GATE_QUIET=1 reports nothing when there is no green run (macos.yml uses it to
# decide whether there is anything left to do).
set -euo pipefail

if [ "$#" -lt 3 ]; then
  echo "usage: release-gate.sh <sha> <branch> <ci|macos>..." >&2
  exit 2
fi
sha=$1
branch=$2
shift 2
repo=${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is not set}

fail() {
  if [ "${GATE_QUIET:-}" != 1 ]; then echo "::error::$1"; fi
}

# check <ci|macos>
check() {
  local workflow events required ids id run verdict state tip newest="" newest_state="" newest_bad=""
  case "$1" in
    ci)
      workflow=ci.yml
      events='["push"]'
      required='["Linux (Ubuntu 24.04)","Linux (Ubuntu 26.04)","MSRV (1.88)","Remote git on git 2.32","Linux namespaces (Ubuntu 24.04)","Linux namespaces (Ubuntu 26.04)"]'
      ;;
    macos)
      workflow=macos.yml
      events='["schedule","workflow_dispatch"]'
      required='["macOS (arm64)","macOS (Intel x86_64)"]'
      ;;
    *)
      echo "release-gate.sh: unknown workflow '$1'" >&2
      exit 2
      ;;
  esac

  # Filtered again here: a run of another commit, branch or event never counts.
  if ! ids="$(gh run list --repo "$repo" --workflow "$workflow" --commit "$sha" --branch "$branch" \
    --limit 100 --json databaseId,headSha,headBranch,event |
    jq -r --arg sha "$sha" --arg branch "$branch" --argjson events "$events" \
      '.[] | select(.headSha == $sha and .headBranch == $branch and (.event | IN($events[]))) | .databaseId')"; then
    fail "Could not list the runs of $workflow (GitHub API error). Run the release again."
    return 1
  fi

  for id in $ids; do
    if ! run="$(gh run view "$id" --repo "$repo" --json status,jobs)"; then
      echo "::warning::Could not read the jobs of $workflow run $id; trying the next run."
      continue
    fi
    # Fails closed: only the word "green" passes, so an empty or unexpected
    # answer never does. `set -e` is off here (check runs under `||`).
    if ! verdict="$(jq -er --argjson required "$required" '
      if type != "object" or (.jobs | type) != "array" or (.status | type) != "string"
      then error("unexpected run")
      else
        (($required - [.jobs[].name]) | map(. + ": missing"))
        + [.jobs[]
           | select(.name | test("^Real codex \\(") | not)
           | select(.conclusion != "success")
           | "\(.name): \(if (.conclusion // "") == "" then .status else .conclusion end)"]
        | if length == 0 then "green" else join(", ") end
      end' <<<"$run")" || [ -z "$verdict" ]; then
      echo "::warning::Could not read the jobs of $workflow run $id; trying the next run."
      continue
    fi
    if [ "$verdict" = green ]; then
      echo "$workflow run $id is green for $sha on $branch."
      return 0
    fi
    state="$(jq -r .status <<<"$run")"
    # Report a run that is still going first, else the newest one.
    if [ -z "$newest" ] || { [ "$state" != completed ] && [ "$newest_state" = completed ]; }; then
      newest=$id newest_state=$state newest_bad=$verdict
    fi
  done

  local head="$workflow has no green run for commit $sha on $branch."
  if [ -n "$newest" ] && [ "$newest_state" != completed ]; then
    fail "$head Run $newest is still going ($newest_bad). Wait for it with: gh run watch $newest --repo $repo ; then run the release again."
  elif [ -n "$newest" ]; then
    fail "$head Run $newest: $newest_bad. Run: gh run rerun $newest --failed --repo $repo ; (or fix it on $branch), wait for it to pass, then run the release again."
  elif [ "$1" = ci ]; then
    fail "$head CI starts by itself on a push to $branch: wait for it with 'gh run list --workflow ci.yml --commit $sha --repo $repo', then run the release again. A version commit pushed by the release workflow has no CI run."
  else
    # A hand-started run only tests the head of the branch.
    if ! tip="$(gh api "repos/$repo/commits/$branch" --jq .sha)" || [ -z "$tip" ]; then
      fail "$head Could not read the head of $branch: run the release again."
    elif [ "$tip" = "$sha" ]; then
      fail "$head Run: gh workflow run macos.yml --ref $branch --repo $repo ; wait for it to pass (gh run watch), then run the release again. It counts only while $branch is still at that commit, so merge nothing until the release is out."
    else
      fail "$head That commit is no longer the head of $branch, so macOS cannot be run on it. Release the new head instead: get it green, then tag it (or run the release again)."
    fi
  fi
  return 1
}

rc=0
for name in "$@"; do
  check "$name" || rc=1
done
exit "$rc"
