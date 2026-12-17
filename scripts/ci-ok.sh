#!/usr/bin/env bash
# The ci-ok verdict. Reads one "<job> <result>" line per dependency of ci-ok
# on stdin: toJSON(needs) from the workflow, reduced to the pairs.
#
# Fails naming every job that was not a success. A skipped job is a failure
# here, not an exemption: every job below is false on a draft only, and this
# aggregate does not run on a draft at all (its own `if:` says so), so a skip
# in a run that reached it means a gate or a dependency was lost.
set -uo pipefail

jobs=(linux-gate test-linux test-macos-gate test-macos oracle-gate oracle
  cli windows-gate cli-windows-x86_64 cli-windows-arm64)

input="$(cat)"

bad=()
for job in "${jobs[@]}"; do
  result="$(printf '%s\n' "$input" | awk -v job="$job" '$1 == job { print $2; exit }')"
  result="${result:-missing}"
  echo "$job: $result"
  if [[ "$result" != success ]]; then
    bad+=("$job")
  fi
done

if (( ${#bad[@]} > 0 )); then
  echo "::error::jobs did not succeed: ${bad[*]}"
  exit 1
fi

echo "all required jobs succeeded"
