#!/usr/bin/env bash
# tests/scripts/ci-upload-artifact.sh -- EVERY UPLOAD WAITS FOR THE ARTIFACT
# SERVICE THROUGH RUST-FS-CORE (rust-fs-core#680, #687).
#
# actions/upload-artifact retries HTTP 429 and 5xx but fails at once on a
# refused connection, so a passing job can go red while the artifact service
# is briefly unreachable. Core's upload-artifact action waits boundedly, then
# uploads once with actions/upload-artifact, a missing file still failing when
# the caller asks for error. Every upload in this repository's workflows must
# go through it, with no direct actions/upload-artifact use left behind.
#
# The oracle job's "Keep the oracle records" step is the one upload here. It
# keeps the validation, format and write records after the guest is destroyed,
# with if: always(), hidden files included and missing records ignored; this
# guard refuses a missing upload, a wrong condition, wrong path, changed
# caller rules or a step that tolerates an upload failure.
#
# Reads the workflows as text with python3's standard library, so it needs no
# YAML module on any runner.
#
#   bash tests/scripts/ci-upload-artifact.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

check() {
    python3 - "$1" <<'PY'
import re
import sys
from pathlib import Path

CORE_UPLOAD = "antimatter-studios/rust-fs-core/.github/actions/upload-artifact@"
root = Path(sys.argv[1])
problems = []

# No workflow may call actions/upload-artifact directly.
uploads = 0
for path in sorted(root.glob("*.y*ml")):
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if line.lstrip().startswith("#"):
            continue
        match = re.search(r"\buses:\s*(\S*upload-artifact\S*)", line)
        if not match:
            continue
        uses = match.group(1)
        uploads += 1
        if not uses.startswith(CORE_UPLOAD):
            problems.append(
                f"{path.name}:{number}: uploads through {uses}, not {CORE_UPLOAD}"
            )
if uploads == 0:
    problems.append("no upload-artifact use found in any workflow")

# The oracle job's record upload keeps every caller rule.
ci = root / "ci.yml"
if not ci.exists():
    problems.append("ci.yml is missing")
else:
    text = ci.read_text()
    job = re.search(r"(?ms)^  oracle:\n(.*?)(?=^  [\w-]+:\n|\Z)", text)
    if not job:
        problems.append("ci.yml has no oracle job")
    else:
        step = re.search(
            r"(?ms)^      - name: Keep the oracle records\n(.*?)(?=^      - |\Z)",
            job.group(1),
        )
        if not step:
            problems.append("the oracle job does not keep the oracle records")
        else:
            body = step.group(1)
            uses = re.search(r"(?m)^        uses:\s*(\S+)", body)
            if not uses or not uses.group(1).startswith(CORE_UPLOAD):
                got = uses.group(1) if uses else "no uses line"
                problems.append(f"the oracle records upload uses {got}")
            cond = re.search(r"(?m)^        if:\s*(.+?)\s*$", body)
            if not cond or cond.group(1) != "always()":
                got = cond.group(1) if cond else "missing"
                problems.append(f"the oracle records upload if is {got}, not always()")
            if re.search(r"(?m)^        continue-on-error:", body):
                problems.append("the oracle records upload sets continue-on-error")
            def field(name):
                lines = body.splitlines()
                for index, line in enumerate(lines):
                    prefix = f"          {name}:"
                    if not line.startswith(prefix):
                        continue
                    value = line[len(prefix):].strip()
                    extra = []
                    for following in lines[index + 1:]:
                        if not following.startswith("            "):
                            break
                        extra.append(following.strip())
                    return "\n".join(([value] if value else []) + extra)
                return ""
            if field("name") != "fat-oracle-records":
                problems.append(
                    f"the oracle records upload name is {field('name')!r}"
                )
            if field("if-no-files-found") != "ignore":
                problems.append(
                    "the oracle records upload if-no-files-found is "
                    f"{field('if-no-files-found')!r}, not 'ignore'"
                )
            if field("include-hidden-files") != "true":
                problems.append(
                    "the oracle records upload include-hidden-files is "
                    f"{field('include-hidden-files')!r}, not 'true'"
                )
            paths = field("path")
            for required in (
                "rust-fs-fat/.vm-share/fat-validation/*/*.fsck",
                "rust-fs-fat/.vm-share/fat-format/*/*.check",
                "rust-fs-fat/.vm-share/fat-write/*/*.inspect",
            ):
                if required not in paths:
                    problems.append(f"the oracle records path omits {required}")

if problems:
    print("\n".join(problems))
sys.exit(1 if problems else 0)
PY
}

work="$(mktemp -d "${TMPDIR:-/tmp}/ci-upload-artifact.XXXXXX")"
trap 'rm -rf "$work"' EXIT
passes=0

if out="$(check "$REPO/.github/workflows")"; then
    echo "ok the real workflows upload through rust-fs-core with the caller rules kept"
    passes=$((passes + 1))
else
    echo "FAIL  the real workflows: $out" >&2
    exit 1
fi

fresh() {
    rm -rf "$work/workflows"
    mkdir -p "$work/workflows"
    cp "$REPO"/.github/workflows/*.yml "$work/workflows/"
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

edit_ci() {
    python3 - "$work/workflows/ci.yml" "$1" "$2" <<'PY'
import sys
path, old, new = sys.argv[1:4]
text = open(path).read()
if old not in text:
    sys.exit(f"mutation target not found: {old!r}")
open(path, "w").write(text.replace(old, new, 1))
PY
}

fresh
edit_ci "uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest" \
        "uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02 # v4.6.2"
expect_refusal "the oracle records upload calls actions/upload-artifact directly"

fresh
edit_ci "      - name: Keep the oracle records" "      - name: Keep the oracle notes"
expect_refusal "the oracle job keeps no records"

fresh
edit_ci "        if: always()
        uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest" \
        "        if: success()
        uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest"
expect_refusal "the oracle records upload runs only on success"

fresh
edit_ci "            rust-fs-fat/.vm-share/fat-format/*/*.check
" ""
expect_refusal "the oracle records path omits the format checks"

fresh
edit_ci "          if-no-files-found: ignore" "          if-no-files-found: error"
expect_refusal "the oracle records upload no longer ignores missing records"

fresh
edit_ci "          include-hidden-files: true" "          include-hidden-files: false"
expect_refusal "the oracle records upload drops hidden files"

fresh
edit_ci "      - name: Keep the oracle records
        if: always()" "      - name: Keep the oracle records
        if: always()
        continue-on-error: true"
expect_refusal "an upload step sets continue-on-error"

echo "ci upload artifacts: $passes cases passed"
