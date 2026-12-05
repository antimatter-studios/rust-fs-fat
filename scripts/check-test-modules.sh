#!/usr/bin/env bash
# Every tests/*.rs must be a module of tests/main.rs, the one integration test
# program (Cargo.toml sets autotests = false). A file left out would compile
# into nothing and its tests would never run; this refuses that. A file that
# Cargo.toml names as a [[test]] of its own (a test that needs its own process)
# is the exception.
set -euo pipefail
cd "$(dirname "$0")/.."
missing=0
for f in tests/*.rs; do
    n=$(basename "$f" .rs)
    [ "$n" = main ] && continue
    grep -qxF "path = \"$f\"" Cargo.toml && continue
    if ! grep -qE "^mod $n;" tests/main.rs; then
        echo "error: $f is not declared in tests/main.rs (add 'mod $n;'), so its tests never run" >&2
        missing=1
    fi
done
exit "$missing"
