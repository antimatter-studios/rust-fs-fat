#!/usr/bin/env bash
# tests/scripts/ci-draft-switch.sh -- a draft pull request takes no runner, and marking
# it ready for review starts its full pipeline (the rollout of rust-fs-ext4#723).
#
# GitHub's default pull_request types are opened, synchronize and reopened, so
# without ready_for_review a draft turned ready starts nothing. And GitHub
# starts a draft's run like any other, so every job that could take a runner
# on its own -- one with no needs:, or one whose condition overrides the
# implicit success() so a skipped dependency does not stop it -- must be false
# for a draft. The guard is true on every other event, so push, merge_group
# and workflow_dispatch runs, and the ci-ok they report, are unchanged. A
# workflow that runs only when a pull request closes is left alone.
#
# `converted_to_draft` is listed too: converting a pull request back to a
# draft starts no run unless the type is named, and a run that skips every
# job is what the concurrency block's cancel-in-progress cancels the
# already-running pipeline with. Nothing else about the guard changes.
#
# Reads the workflows as text with python3's standard library, one job at a
# time, so it needs no YAML module on any runner.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
python3 - "$ROOT/.github/workflows" <<'PY'
import re
import sys
from pathlib import Path

READY_PR = "github.event_name != 'pull_request' || !github.event.pull_request.draft"
TYPES = ["opened", "synchronize", "reopened", "ready_for_review", "converted_to_draft"]
OVERRIDES = ("always()", "cancelled()", "failure()", "success()")


def triggers(text):
    on = re.search(r"(?ms)^on:\n(.*?)^\S", text)
    if not on or not re.search(r"(?m)^  pull_request:", on.group(1)):
        return None
    types = re.search(r"(?m)^  pull_request:\n    types: \[(.*)\]", on.group(1))
    return [t.strip() for t in types.group(1).split(",")] if types else []


def jobs(text):
    body = text.split("\njobs:\n", 1)[1]
    for match in re.finditer(r"(?ms)^  ([\w-]+):\n(.*?)(?=^  [\w-]+:\n|\Z)", body):
        name, job = match.groups()
        needs = re.search(r"(?m)^    needs:", job) is not None
        condition = re.search(r"(?m)^    if: (.*)\n((?:      .*\n)*)", job)
        if condition is None:
            yield name, needs, ""
            continue
        head, rest = condition.groups()
        text = " ".join(line.strip() for line in rest.splitlines()) if head == ">-" else head
        yield name, needs, text.strip()


failures, checked = [], 0
for path in sorted(Path(sys.argv[1]).glob("*.y*ml")):
    text = path.read_text()
    types = triggers(text)
    if types is None or (types and set(types) <= {"closed"}):
        continue
    checked += 1
    failures += [f"{path.name}: missing pull_request.types entry {t}" for t in TYPES if t not in types]
    for name, needs, condition in jobs(text):
        compact = "".join(condition.split())
        if (not needs or any(f in compact for f in OVERRIDES)) and condition != READY_PR \
                and not condition.startswith(f"({READY_PR}) && "):
            failures.append(f"{path.name}: jobs.{name} needs a draft guard")
for failure in failures:
    print(f"  FAIL  {failure}")
if failures:
    sys.exit(f"ci-draft-switch: {len(failures)} problems")
print(f"ci-draft-switch: {checked} pull request workflows skip drafts and start when one is ready")
PY
