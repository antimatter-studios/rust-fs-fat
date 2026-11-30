#!/usr/bin/env bash
# check-images-on-disk.sh -- NO TEST HOLDS A DISK IMAGE IN MEMORY.
#
# A test's volume lives in an image file on disk: tests/support/mod.rs's Disk
# (over rust-fs-core's test_support::FileVolume) for the write and read
# tests, the oracle fixtures' files for the oracle tests. On disk its bytes
# are the page cache, which the kernel gives back under pressure; in memory
# they are the test process's own, held for the whole test and multiplied by
# every test libtest runs at once. Tests read the structures they inspect and
# compare whole volumes through on-disk copies a mebibyte at a time.
#
# This refuses, in tests/ and in src/'s #[cfg(test)] modules, the patterns
# that held whole images:
#   1. a block device over memory: `impl BlockRead`/`BlockDevice` for a type
#      whose definition holds a Vec<u8> or a map;
#   2. a whole-image Vec volume: `vec![..; N * MIB]`, `vec![..; N * 512]`,
#      `vec![..; size as usize]` and the like, and the salvage conformance
#      set's Vec form (`Driver`, `Damaged`) where `SourceDriver` and `Overlay`
#      keep the images as sources;
#   3. a whole-file read of an image: `fs::read` of an image, VHD or image
#      path, or `read_to_end`.
#
# A toy device of a few KiB that models a single structure may stay: the
# line above its struct says so with `toy image:` and why.
#
# Exit 0 when nothing is found, 1 with each finding as FILE:LINE: TEXT.
set -uo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root" || exit 2

found=0
report() {
    printf '%s: %s\n' "$1" "$2"
    found=1
}

files=()
while IFS= read -r file; do
    files+=("$file")
done < <(find tests src -name '*.rs' -type f | sort)

# 1. Block devices over memory.
for file in "${files[@]}"; do
    types="$(sed -n -E 's/.*impl(<[^>]*>)? *(fs_core::)?(BlockRead|BlockDevice) for ([A-Za-z_][A-Za-z0-9_]*).*/\4/p' "$file" | sort -u)"
    for type in $types; do
        # The struct's definition: its line through the first line ending in
        # `;` or `}` at the start of a line.
        definition="$(awk -v type="$type" '
            $0 ~ "^[ \t]*(pub(\\([a-z]+\\))? )?struct " type "([^A-Za-z0-9_]|$)" { on = 1; start = NR }
            on { print NR ": " $0 }
            on && ($0 ~ /;[ \t]*$/ || $0 ~ /^[ \t]*}/) { exit }
        ' "$file")"
        [ -n "$definition" ] || continue
        if printf '%s\n' "$definition" | grep -qE 'Vec<u8>|HashMap|BTreeMap'; then
            start="${definition%%:*}"
            above="$(sed -n "$((start - 1))p" "$file")"
            case "$above" in
                *"toy image:"*) continue ;;
            esac
            report "$file:$start" "$type is a block device over memory; keep the image on disk (tests/support Disk, test_support::FileVolume)"
        fi
    done
done

# 2 and 3. Whole-image Vec volumes and whole-file image reads, in test code:
# every line of tests/, and src/ from its #[cfg(test)] on.
test_lines() {
    awk '
        FNR == 1 { on = (FILENAME ~ /^tests\//) }
        /^[ \t]*#\[cfg\(test\)\]/ { on = 1 }
        on { print FILENAME ":" FNR ":" $0 }
    ' "${files[@]}"
}
patterns=(
    'vec!\[[^];]*;[^]]*\b(MIB|MiB)\b[^]]*\]'
    'vec!\[[^];]*;[^]]*\* *512\]'
    'vec!\[[^];]*;[[:space:]]*(size|bytes) as usize\]'
    '\bDamaged::new\b'
    'impl +Driver +for\b'
    'salvage::\{[^}]*\bDriver\b'
    '\bfs::read\(&?(image|vhd|good|path)\b'
    '\bfs::read\([^)]*\.(img|vhd)\b'
    'read_to_end\('
)
for pattern in "${patterns[@]}"; do
    while IFS= read -r hit; do
        [ -n "$hit" ] || continue
        report "$(cut -d: -f1-2 <<<"$hit")" "$(cut -d: -f3- <<<"$hit" | sed -E 's/^[[:space:]]+//')"
    done < <(test_lines | grep -E "^[^:]+:[0-9]+:.*$pattern")
done

if [ "$found" -ne 0 ]; then
    echo "check-images-on-disk: a test holds a disk image in memory; see the header of scripts/check-images-on-disk.sh" >&2
    exit 1
fi
echo "check-images-on-disk: no test holds a disk image in memory (${#files[@]} files)"
