#!/usr/bin/env bash
# tests/scripts/keep-chore-workflow.sh -- A KEPT COPY OF CHORE IS MAINTAINED
# ON MAIN (rust-fs-core#658, #687).
#
# install-chore falls back on the last tarball it verified when the release
# storage is down, and GitHub serves a cache entry to every branch only when
# the default branch saved it, dropping an entry unused for seven days. This
# repository's pushes to main have been rarer than that, so keep-chore.yml
# calls rust-fs-core's keep-chore workflow on a schedule that saves the copy
# for Linux x86_64 and macOS arm64 more than once a week.
#
# Refuses a missing workflow, a wrong callee, no schedule, or a schedule that
# cannot keep a copy within seven days.
#
#   bash tests/scripts/keep-chore-workflow.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

check() {
    python3 - "$1" <<'PY'
import re
import sys
from pathlib import Path

root = Path(sys.argv[1])
path = root / "keep-chore.yml"
if not path.exists():
    sys.exit("keep-chore.yml is missing")
text = path.read_text()
problems = []
callee = "uses: antimatter-studios/rust-fs-core/.github/workflows/keep-chore.yml@latest"
if callee not in text:
    problems.append(f"keep-chore.yml does not call {callee}")
if not re.search(r"(?m)^  workflow_dispatch:\s*$", text):
    problems.append("keep-chore.yml has no workflow_dispatch")
cron = re.search(r"(?m)^      - cron:\s*['\"]?([^'\"\n]+)['\"]?\s*$", text)
if not cron:
    problems.append("keep-chore.yml has no schedule cron")
else:
    fields = cron.group(1).split()
    if len(fields) != 5:
        problems.append(f"keep-chore.yml cron {cron.group(1)!r} is not five fields")
    else:
        days = fields[4]
        if days == "*":
            count = 7
        elif days.startswith("*/"):
            count = len(range(int(days[2:]), 7, int(days[2:])))
        else:
            count = len(days.split(","))
        if count < 2:
            problems.append(
                f"keep-chore.yml runs {count} time(s) a week; needs at least 2 so a copy is kept within seven days"
            )
if problems:
    print("\n".join(problems))
sys.exit(1 if problems else 0)
PY
}

work="$(mktemp -d "${TMPDIR:-/tmp}/keep-chore-check.XXXXXX")"
trap 'rm -rf "$work"' EXIT
passes=0

if out="$(check "$REPO/.github/workflows")"; then
    echo "ok keep-chore.yml calls core's workflow twice a week"
    passes=$((passes + 1))
else
    echo "FAIL  keep-chore.yml: $out" >&2
    exit 1
fi

fresh() {
    rm -rf "$work/workflows"
    mkdir -p "$work/workflows"
    cp "$REPO"/.github/workflows/*.yml "$work/workflows/" 2>/dev/null || true
}

expect_refusal() {
    what="$1"
    if out="$(check "$work/workflows" 2>&1)"; then
        echo "FAIL  the guard passes a copy where $what" >&2
        exit 1
    fi
    echo "ok refused: $what"
    passes=$((passes + 1))
}

fresh
rm "$work/workflows/keep-chore.yml"
expect_refusal "keep-chore.yml is missing"

fresh
sed -i 's|rust-fs-core/.github/workflows/keep-chore.yml@latest|rust-fs-core/.github/workflows/keep-chore.yml@v0.1.0|' \
    "$work/workflows/keep-chore.yml"
expect_refusal "keep-chore.yml calls a pinned tag instead of latest"

fresh
sed -i 's/24 5 \* \* 1,4/24 5 * * 1/' "$work/workflows/keep-chore.yml"
# The real cron line may differ; force one run a week directly.
python3 - "$work/workflows/keep-chore.yml" <<'PY'
import re, sys
p = sys.argv[1]
t = open(p).read()
t = re.sub(r"(?m)^(\s*- cron:).*$", r"\1 '24 5 * * 1'", t, count=1)
open(p, "w").write(t)
PY
expect_refusal "keep-chore.yml runs only once a week"

fresh
python3 - "$work/workflows/keep-chore.yml" <<'PY'
import re, sys
p = sys.argv[1]
t = open(p).read()
t = re.sub(r"(?m)^  workflow_dispatch:\n", "", t, count=1)
open(p, "w").write(t)
PY
expect_refusal "keep-chore.yml has no workflow_dispatch"

echo "keep-chore workflow: $passes cases passed"
