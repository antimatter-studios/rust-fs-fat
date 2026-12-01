# Emit a bounded diagnostic from the checker's on-disk transcript.
fsck_excerpt() {
    local file="$1" edge=32768
    if [ "$(wc -c <"$file")" -le "$((2 * edge))" ]; then
        cat "$file"
    else
        head -c "$edge" "$file"
        printf '\n[fsck output truncated]\n'
        tail -c "$edge" "$file"
    fi
}
