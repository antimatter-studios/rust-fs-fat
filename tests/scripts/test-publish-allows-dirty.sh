#!/usr/bin/env bash
# The publish job drops the test-only sections before `cargo publish`, which
# dirties Cargo.toml and Cargo.lock. `cargo publish` refuses a dirty working
# tree unless it is given `--allow-dirty`, as `publish-dry-run` already does;
# without it the v0.2.1 release failed before uploading anything (#71).
#
#   bash tests/scripts/test-publish-allows-dirty.sh
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/release.yml"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"

python3 - "$WORKFLOW" <<'PY' || fail "the publish job's cargo publish does not allow the tree it dirties"
import re
import sys
from pathlib import Path

text = Path(sys.argv[1]).read_text()
job = re.search(r"(?ms)^  publish:\n(.*?)(?=^  [\w-]+:\n|\Z)", text)
if not job:
    sys.exit("no publish job in release.yml")
step = re.search(r"(?ms)^      - name: cargo publish\n(.*?)(?=^      - |\Z)", job.group(1))
if not step:
    sys.exit("no 'cargo publish' step in the publish job")
if "--allow-dirty" not in step.group(1):
    sys.exit("the 'cargo publish' step does not pass --allow-dirty")
fetch = re.search(r"(?ms)^      - name: fetch the published \.crate for the attestation\n(.*?)(?=^      - |\Z)", job.group(1))
if not fetch:
    sys.exit("no step fetches the published .crate for the attestation")
attest = re.search(r"(?ms)^      - uses: actions/attest-build-provenance@[^\n]+\n(.*?)(?=^      - |\Z)", job.group(1))
if not attest:
    sys.exit("no attest-build-provenance step in the publish job")
if "if:" in attest.group(1):
    sys.exit("the attestation step is conditional, so an already-published version gets none")
PY

echo "PASS  the publish job's cargo publish allows the tree it dirties"
