#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# Check the workflow wiring as well as the helper. Accept a workflow directory
# so the guard can also be run against the original inline install steps.
python3 - "${1:-$repo/.github/workflows}" <<'PY'
from pathlib import Path
import re
import sys

# Match the workflow's job and step blocks without a Python package install.
workflows = Path(sys.argv[1])
helper = "scripts/ci-ensure-build-essential.sh"
affected = {
    "ci.yml": ("test-linux", "test-macos", "oracle", "cli"),
    "release.yml": ("test",),
}
errors = []
for filename, expected_jobs in affected.items():
    workflow = (workflows / filename).read_text()
    jobs = re.split(r"^  ([\w-]+):[ \t]*$", workflow.split("\njobs:\n", 1)[1], flags=re.M)
    blocks = dict(zip(jobs[1::2], jobs[2::2]))
    for job in expected_jobs:
        steps = re.split(r"^      - ", blocks.get(job, ""), flags=re.M)
        toolchain = [step for step in steps
                     if step.splitlines()[0:1] == ["name: C toolchain for the gated runner"]]
        expected = ["name: C toolchain for the gated runner"]
        if job in ("test-linux", "test-macos"):
            expected.append("if: runner.os == 'Linux'")
        if job == "cli":
            expected.append("working-directory: rust-fs-fat")
        expected.append(f"run: bash {helper}")
        if len(toolchain) != 1 or toolchain[0].strip().split() != " ".join(expected).split():
            errors.append(f"{filename}:{job}: expected C toolchain step to call {helper} on Linux")
        if job == "cli":
            stock = [step for step in steps if step.startswith("name: Stock runner tools")]
            guarded = """name: Stock runner tools run: |
                if ! command -v jq >/dev/null || ! command -v python3 >/dev/null; then
                sudo apt-get update -qq
                sudo apt-get install -y -qq jq python3
                fi"""
            if len(stock) != 1 or stock[0].split() != guarded.split():
                errors.append(f"{filename}:{job}: apt must run only when jq or python3 is missing")

if errors:
    sys.exit("\n".join(errors))
PY

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export PATH="$work:$PATH" CALLS="$work/calls"

cat >"$work/dpkg-query" <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$#" == 3 && "$1" == -W && "$2" == '-f=${db:Status-Status}' ]] || exit 99
echo "query $3" >>"$CALLS"
case "$3" in
    build-essential)
        printf '%s' "$PACKAGE_STATUS"
        exit "${QUERY_RESULT:-0}"
        ;;
    gcc|g++|make|libc6-dev)
        [[ "${TOOLCHAIN_PARTS:-}" == installed && "$3" != "${MISSING_PART:-}" ]] || exit 1
        printf installed
        ;;
    *) exit 99 ;;
esac
STUB
cat >"$work/sudo" <<'STUB'
#!/usr/bin/env bash
set -eu
printf '%s\n' "$*" >>"$CALLS"
if [[ "$*" == 'apt-get update' ]]; then
    exit "${UPDATE_RESULT:-0}"
fi
exit "${INSTALL_RESULT:-0}"
STUB
chmod +x "$work"/{dpkg-query,sudo}

run() {
    : >"$CALLS"
    env RUNNER_OS=Linux RUNNER_ENVIRONMENT=self-hosted PACKAGE_STATUS=installed \
        "$@" bash "$repo/scripts/ci-ensure-build-essential.sh"
}

run RUNNER_ENVIRONMENT=github-hosted
[[ "$(cat "$CALLS")" == "query build-essential" ]]
run RUNNER_ENVIRONMENT=github-hosted PACKAGE_STATUS= QUERY_RESULT=1 TOOLCHAIN_PARTS=installed
[[ "$(cat "$CALLS")" == $'query build-essential\nquery gcc\nquery g++\nquery make\nquery libc6-dev' ]] || {
    echo 'FAIL: a complete hosted toolchain without the metapackage should not run apt' >&2
    cat "$CALLS" >&2
    exit 1
}
run PACKAGE_STATUS= QUERY_RESULT=1 TOOLCHAIN_PARTS=installed MISSING_PART=libc6-dev
[[ "$(cat "$CALLS")" == $'query build-essential\nquery gcc\nquery g++\nquery make\nquery libc6-dev\napt-get update\napt-get install -y build-essential' ]]
run RUNNER_ENVIRONMENT=github-hosted PACKAGE_STATUS= QUERY_RESULT=1
[[ "$(cat "$CALLS")" == $'query build-essential\nquery gcc\napt-get update\napt-get install -y build-essential' ]]
run
[[ "$(cat "$CALLS")" == "query build-essential" ]]
run PACKAGE_STATUS= QUERY_RESULT=1
[[ "$(cat "$CALLS")" == $'query build-essential\nquery gcc\napt-get update\napt-get install -y build-essential' ]]
run PACKAGE_STATUS=unpacked
[[ "$(cat "$CALLS")" == $'query build-essential\nquery gcc\napt-get update\napt-get install -y build-essential' ]]

status=0
run PACKAGE_STATUS=unpacked UPDATE_RESULT=42 || status=$?
[[ "$status" == 42 && "$(cat "$CALLS")" == $'query build-essential\nquery gcc\napt-get update' ]]
status=0
run PACKAGE_STATUS=unpacked INSTALL_RESULT=43 || status=$?
[[ "$status" == 43 ]]

echo "ci-ensure-build-essential: 5 workflow steps and 9 helper cases passed"
