#!/usr/bin/env bash
# The Rust tests run on the host. Build the independent fixtures once in
# the harness guest and share them with every Cargo test binary.
set -euo pipefail

vm="${FLTH_VM:-../fs-linux-test-harness/scripts/vm.sh}"
share="$("$vm" share)"
[ -n "$share" ] && [ -d "$share" ] ||
    { echo "test-oracle: the test VM share is missing; run 'chore test:oracle'" >&2; exit 1; }
scratch="$(mktemp -d "$share/fat-fixtures.XXXXXX")"
cleanup() {
    if [ "$?" -eq 0 ]; then
        rm -rf -- "$scratch"
    else
        echo "test-oracle: kept the failed run in $scratch" >&2
    fi
}
trap cleanup EXIT
export FAT_VALIDATION_DIR="$scratch/fixtures"
"$vm" exec "cd /repo && bash validation/generate.sh '/share/${scratch##*/}/fixtures'"

# Keep the records CI already collects when it tears down the guest.
records="$share/fat-validation"
[ ! -L "$records" ]
mkdir -p -- "$records"
cp --remove-destination --target-directory="$records" -- \
    "$FAT_VALIDATION_DIR"/*.fsck "$FAT_VALIDATION_DIR"/*.manifest \
    "$FAT_VALIDATION_DIR"/*.recipe "$FAT_VALIDATION_DIR"/tools.txt
cargo test --locked --features cli,oracle "$@"
