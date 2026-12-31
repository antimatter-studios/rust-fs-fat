#!/usr/bin/env bash
# A release is created as a draft with its crate, and published by release-cli
# only once every tool is attached (rust-fs-core#674, #675).
#
# release-cli's attach job is the last writer: it expects a caller that attaches
# its .crate to create the release with `gh release create --draft` and pass
# `crate: true`, so the release stays a draft until core has verified every
# asset and only then becomes public/latest. A caller that publishes its own
# release re-opens the window this change closes.
#
# The publish job's own step is run against a stand-in `gh`, not only scanned:
# it must create a draft when no release exists, reuse the release on a re-run,
# and upload the packaged crate. Reads the workflows as text with python3's
# standard library, so it needs no YAML module on any runner.
#
#   bash tests/scripts/test-release-is-created-as-a-draft.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORKFLOW="$REPO/.github/workflows/release.yml"

fail() { echo "FAIL  $*" >&2; exit 1; }

command -v python3 >/dev/null 2>&1 || fail "python3 is required; run 'chore tools'"

SANDBOX="$(mktemp -d)"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM
mkdir -p "$SANDBOX/bin" "$SANDBOX/target/package"
: > "$SANDBOX/target/package/rust-fs-fat32-1.2.3.crate"

cat > "$SANDBOX/bin/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_LOG"
case "$1 $2" in
    "release view") exit "${GH_VIEW_STATUS:-0}" ;;
    "release edit"|"release create"|"release upload") exit 0 ;;
    *) echo "stand-in gh: unknown command: $*" >&2; exit 1 ;;
esac
EOF
chmod +x "$SANDBOX/bin/gh"

python3 - "$WORKFLOW" "$SANDBOX" <<'PY' || fail "release.yml does not create its release as a draft with its crate"
import os, re, sys

workflow, out = sys.argv[1:]
text = open(workflow).read()


def need(condition, message):
    if not condition:
        sys.exit(message)


def job(name):
    match = re.search(
        rf"(?ms)^  {re.escape(name)}:\n(.*?)(?=^  [A-Za-z0-9_-]+:\n|\Z)", text
    )
    return match.group(1) if match else ""


def steps_of(block):
    return re.split(r"(?m)^      - ", block)[1:]


cli = job("cli")
need(cli, "no cli job in release.yml")
needs = re.search(r"(?m)^    needs:\s*(.+?)\s*$", cli)
need(needs and re.search(r"\bpublish\b", needs.group(1)),
     "release jobs.cli must wait for `publish` so the .crate exists before release-cli publishes")
with_block = re.search(r"(?ms)^    with:\n(.*?)(?=^    [a-z_]+:|\Z)", cli)
need(with_block and re.search(r"(?m)^      crate:\s*true\s*$", with_block.group(1)),
     "release jobs.cli must pass `crate: true`: release-cli must refuse to publish without the .crate")
uses = re.search(r"(?m)^    uses:\s*(\S+)(?:\s+#\s*(\S+))?\s*$", cli)
need(uses, "release jobs.cli must call release-cli by a full commit SHA with its core release tag")
pin = re.fullmatch(
    r"antimatter-studios/rust-fs-core/\.github/workflows/release-cli\.yml@([0-9a-f]{40})",
    uses.group(1),
)
need(pin, f"release jobs.cli must pin release-cli by a full commit SHA, found {uses.group(1)!r}")
tag = uses.group(2) or ""
version = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", tag)
need(version and tuple(int(part) for part in version.groups()) >= (0, 8, 0),
     f"release jobs.cli pins {tag or 'no tag'}; v0.8.0 or newer carries the `crate` input")

publish = job("publish")
need(publish, "no publish job in release.yml")
perms = re.search(r"(?ms)^    permissions:\n(.*?)(?=^    [a-z_]+:|\Z)", publish)
need(perms and re.search(r"(?m)^      contents:\s*write\s*$", perms.group(1)),
     "release jobs.publish must hold `contents: write` to create the draft and upload the .crate")

steps = steps_of(publish)
attest = [i for i, step in enumerate(steps)
          if re.search(r"(?m)^\s*uses:\s*actions/attest-build-provenance@", step)]
creates = [i for i, step in enumerate(steps) if "gh release create" in step]
need(len(attest) == 1,
     f"release jobs.publish must have one attest-build-provenance step, found {len(attest)}")
need(len(creates) == 1,
     f"release jobs.publish must have one step that creates the release, found {len(creates)}")
need(attest[0] < creates[0],
     "release jobs.publish must attest the crate before attaching it to the release")

notes = [step for step in steps if "antimatter-studios/agent-skills/.github/actions/changelog-notes@" in step]
need(len(notes) == 1,
     f"release jobs.publish must have one changelog-notes step, found {len(notes)}")
need(re.search(r"(?m)^\s*output-file:\s*\$\{\{\s*runner\.temp\s*\}\}/release-notes\.md\s*$", notes[0]),
     "release jobs.publish must write the release notes to ${{ runner.temp }}/release-notes.md")

create = steps[creates[0]]
run_match = re.search(r"(?ms)^\s*run:\s*\|\n(.*)", create)
need(run_match, "the release create step in jobs.publish has no `run: |` block")
lines = run_match.group(1).splitlines()
indent = min(len(line) - len(line.lstrip(" ")) for line in lines if line.strip())
run = "\n".join(line[indent:] if len(line) >= indent else line for line in lines) + "\n"
need(re.search(r"gh release create[^\n]*--draft\b[^\n]*--verify-tag\b|gh release create[^\n]*--verify-tag\b[^\n]*--draft\b", run),
     "release jobs.publish must create the GitHub release with `--draft --verify-tag`")
need("gh release edit" in run,
     "release jobs.publish must update an existing release in place on a re-run")
need('$RUNNER_TEMP/release-notes.md' in run,
     "release jobs.publish must pass the runner.temp release notes to gh")
need("gh release upload" in run and "target/package/*.crate" in run and "--clobber" in run,
     "release jobs.publish must upload `target/package/*.crate --clobber` to the release")

open(os.path.join(out, "step.sh"), "w").write(run)
PY

run_step() {
    local expected="$1" log="$2"
    : > "$log"
    (
        cd "$SANDBOX" &&
        PATH="$SANDBOX/bin:$PATH" \
        GH_LOG="$log" \
        GH_VIEW_STATUS="$expected" \
        GH_TOKEN=stand-in \
        GH_REPO=antimatter-studios/rust-fs-fat \
        GITHUB_REF_NAME=v1.2.3 \
        GITHUB_REPOSITORY=antimatter-studios/rust-fs-fat \
        RUNNER_TEMP="$SANDBOX" \
        bash --noprofile --norc -eo pipefail "$SANDBOX/step.sh"
    ) > "$SANDBOX/step.log" 2>&1
    local status=$?
    [ "$status" -eq 0 ] || fail "the publish release step failed (status $status):"$'\n'"$(cat "$SANDBOX/step.log")"
}

run_step 1 "$SANDBOX/fresh.log"
grep -qE '^release create v1\.2\.3 .*--draft( |$)' "$SANDBOX/fresh.log" ||
    fail "a fresh release was not created with --draft:"$'\n'"$(cat "$SANDBOX/fresh.log")"
grep -qE '^release upload v1\.2\.3 target/package/rust-fs-fat32-1\.2\.3\.crate --clobber$' "$SANDBOX/fresh.log" ||
    fail "the packaged .crate was not uploaded to the release:"$'\n'"$(cat "$SANDBOX/fresh.log")"

run_step 0 "$SANDBOX/existing.log"
! grep -q '^release create ' "$SANDBOX/existing.log" ||
    fail "an existing release was created a second time:"$'\n'"$(cat "$SANDBOX/existing.log")"
grep -q '^release edit v1\.2\.3 ' "$SANDBOX/existing.log" ||
    fail "an existing release was not updated in place:"$'\n'"$(cat "$SANDBOX/existing.log")"
grep -qE '^release upload v1\.2\.3 target/package/rust-fs-fat32-1\.2\.3\.crate --clobber$' "$SANDBOX/existing.log" ||
    fail "the packaged .crate was not uploaded on a re-run:"$'\n'"$(cat "$SANDBOX/existing.log")"

echo "PASS  the release is created as a draft, the crate uploaded, and release-cli publishes it last"
