#!/usr/bin/env bash
# Read one "<job> <result>" line per dependency of ci-ok.
set -euo pipefail

jobs=(linux-gate test-linux test-macos-gate test-macos oracle-gate oracle cli)
input="$(cat)"

bad=()
for job in "${jobs[@]}"; do
  result="$(awk -v job="$job" '$1 == job { print $2; exit }' <<< "$input")"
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
