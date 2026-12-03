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

if errors:
    sys.exit("\n".join(errors))
PY

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export PATH="$work:$PATH" CALLS="$work/calls"

cat >"$work/dpkg-query" <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$*" == '-W -f=${db:Status-Status} build-essential' ]]
printf '%s\n' dpkg-query >>"$CALLS"
printf '%s' "$PACKAGE_STATUS"
exit "${QUERY_RESULT:-0}"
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
[[ "$(cat "$CALLS")" == dpkg-query ]]
run RUNNER_ENVIRONMENT=github-hosted PACKAGE_STATUS= QUERY_RESULT=1
[[ "$(cat "$CALLS")" == $'dpkg-query\napt-get update\napt-get install -y build-essential' ]]
run
[[ "$(cat "$CALLS")" == dpkg-query ]]
run PACKAGE_STATUS= QUERY_RESULT=1
[[ "$(cat "$CALLS")" == $'dpkg-query\napt-get update\napt-get install -y build-essential' ]]
run PACKAGE_STATUS=unpacked
[[ "$(cat "$CALLS")" == $'dpkg-query\napt-get update\napt-get install -y build-essential' ]]

status=0
run PACKAGE_STATUS=unpacked UPDATE_RESULT=42 || status=$?
[[ "$status" == 42 && "$(cat "$CALLS")" == $'dpkg-query\napt-get update' ]]
status=0
run PACKAGE_STATUS=unpacked INSTALL_RESULT=43 || status=$?
[[ "$status" == 43 ]]

echo "ci-ensure-build-essential: 5 workflow steps and 7 helper cases passed"
